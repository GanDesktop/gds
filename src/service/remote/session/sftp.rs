use super::super::*;
use crate::service::task_manager::{self, Scope};
use russh::{
    client,
    keys::{self, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
};
use russh_sftp::{
    client::SftpSession,
    protocol::{FileAttributes, OpenFlags},
};
use std::{
    borrow::Cow,
    collections::HashSet,
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, UNIX_EPOCH},
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

const SSH_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const SSH_INACTIVITY_TIMEOUT: Duration = Duration::from_secs(60);
const SSH_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const SSH_KEEPALIVE_MAX: usize = 3;
const PROBE_PUBLIC_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";

pub(super) struct Client {
    ssh: Mutex<Option<client::Handle<Verifier>>>,
    files: SftpSession,
}

struct Verifier {
    scope: Scope,
    host: String,
    port: u16,
    known_hosts: PathBuf,
    challenges: mpsc::Sender<HostKeyChallenge>,
}

fn map_task_error(operation: &'static str, error: task_manager::Error) -> Error {
    match error {
        task_manager::Error::Closed(_) => Error::Cancelled,
        other => Error::protocol(operation, other),
    }
}

fn known_hosts_authority(host: &str, port: u16) -> Cow<'_, str> {
    if port == 22 {
        Cow::Borrowed(host)
    } else {
        Cow::Owned(format!("[{host}]:{port}"))
    }
}

fn parse_known_hosts_line(line: &str) -> Option<(&str, &str, &str)> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('@') {
        return None;
    }
    let hosts_end = trimmed.find(char::is_whitespace)?;
    let hosts = &trimmed[..hosts_end];
    let remainder = trimmed[hosts_end..].trim_start();
    let mut parts = remainder.split_whitespace();
    let line_algo = parts.next()?;
    let _key_blob = parts.next()?;
    Some((hosts, line_algo, remainder))
}

fn match_hashed_hosts(
    host: &str,
    port: u16,
    candidates: &[&str],
) -> anyhow::Result<HashSet<String>> {
    if candidates.is_empty() {
        return Ok(HashSet::new());
    }
    // Delegate HMAC-SHA1 verification of `|1|salt|hash` tokens to `russh`'s own
    // `known_host_keys_path` parser using a headerless temporary file where each
    // 1-based line number maps directly back to `candidates[line - 1]`.
    let mut probe = tempfile::NamedTempFile::new()?;
    for candidate in candidates {
        writeln!(probe, "{candidate} {PROBE_PUBLIC_KEY}")?;
    }
    probe.as_file().flush()?;
    let matched = keys::known_hosts::known_host_keys_path(host, port, probe.path())?;
    Ok(matched
        .into_iter()
        .filter_map(|(line_num, _)| candidates.get(line_num.saturating_sub(1)).copied())
        .map(str::to_owned)
        .collect())
}

fn rotate_known_hosts(
    previous_text: &str,
    host: &str,
    port: u16,
    algorithm: &str,
    openssh_key: &str,
) -> anyhow::Result<String> {
    let authority = known_hosts_authority(host, port);
    let mut seen_hashed = HashSet::new();
    let mut hashed_candidates = Vec::new();
    for line in previous_text.lines() {
        if let Some((hosts, line_algo, _)) = parse_known_hosts_line(line)
            && line_algo == algorithm
        {
            for entry in hosts.split(',') {
                if entry.starts_with("|1|") && seen_hashed.insert(entry) {
                    hashed_candidates.push(entry);
                }
            }
        }
    }
    let matched_hashed = match_hashed_hosts(host, port, &hashed_candidates)?;

    let mut kept = Vec::new();
    for line in previous_text.lines() {
        if line.trim().is_empty() {
            if !kept.is_empty() {
                kept.push(String::new());
            }
            continue;
        }
        let Some((hosts, line_algo, remainder)) = parse_known_hosts_line(line) else {
            kept.push(line.to_owned());
            continue;
        };
        if line_algo != algorithm {
            kept.push(line.to_owned());
            continue;
        }
        let mut removed_any = false;
        let mut remaining_hosts = Vec::new();
        for entry in hosts.split(',') {
            let matches = if entry.starts_with("|1|") {
                matched_hashed.contains(entry)
            } else {
                entry == authority.as_ref()
            };
            if matches {
                removed_any = true;
            } else if !entry.is_empty() {
                remaining_hosts.push(entry);
            }
        }
        if !removed_any {
            kept.push(line.to_owned());
        } else if !remaining_hosts.is_empty() {
            kept.push(format!("{} {remainder}", remaining_hosts.join(",")));
        }
    }
    while kept.last().is_some_and(|line| line.trim().is_empty()) {
        kept.pop();
    }

    let mut output = String::new();
    for line in kept {
        output.push_str(&line);
        output.push('\n');
    }
    output.push_str(&format!("{authority} {}\n", openssh_key.trim()));
    Ok(output)
}

impl Verifier {
    async fn record_known_host(&self, key: &keys::PublicKey) -> anyhow::Result<()> {
        let cancel = self.scope.token();
        if cancel.is_cancelled() {
            return Err(Error::Cancelled.into());
        }
        let known_hosts = self.known_hosts.clone();
        let host = self.host.clone();
        let port = self.port;
        let algorithm = key.algorithm().as_str().to_owned();
        let openssh_key = key.to_openssh()?;
        self.scope
            .spawn_blocking_named("Record SSH known host", move || {
                Self::write_known_host_if_active(
                    &known_hosts,
                    &host,
                    port,
                    &algorithm,
                    &openssh_key,
                    &cancel,
                )
            })
            .await
            .map_err(|error| map_task_error("SSH known_hosts write", error))?
    }

    fn write_known_host_if_active(
        known_hosts: &Path,
        host: &str,
        port: u16,
        algorithm: &str,
        openssh_key: &str,
        cancel: &CancellationToken,
    ) -> anyhow::Result<()> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled.into());
        }
        let store = crate::persistence::File::new(known_hosts.to_path_buf());
        let previous = store.read()?;
        let previous_text = std::str::from_utf8(previous.as_deref().unwrap_or_default())?;
        let text = rotate_known_hosts(previous_text, host, port, algorithm, openssh_key)?;
        if cancel.is_cancelled() {
            return Err(Error::Cancelled.into());
        }
        store.write(previous.as_deref(), text.as_bytes())?;
        Ok(())
    }

    #[cfg(test)]
    fn write_known_host(
        known_hosts: &Path,
        host: &str,
        port: u16,
        algorithm: &str,
        openssh_key: &str,
    ) -> anyhow::Result<()> {
        Self::write_known_host_if_active(
            known_hosts,
            host,
            port,
            algorithm,
            openssh_key,
            &CancellationToken::new(),
        )
    }
}

impl client::Handler for Verifier {
    type Error = anyhow::Error;

    async fn check_server_key(
        &mut self,
        offered: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let cancel = self.scope.token();
        if cancel.is_cancelled() {
            return Err(Error::Cancelled.into());
        }
        let key = offered.public_key();
        let host = self.host.clone();
        let port = self.port;
        let known_hosts = self.known_hosts.clone();
        let known = self
            .scope
            .spawn_blocking_named("Read SSH known_hosts", move || {
                keys::known_hosts::known_host_keys_path(&host, port, &known_hosts)
            })
            .await
            .map_err(|error| map_task_error("SSH known_hosts read", error))??;
        if known.iter().any(|(_, old)| old == &key) {
            return Ok(true);
        }
        let changed = !known.is_empty();
        let (answer, reply) = oneshot::channel();
        let challenge = HostKeyChallenge {
            host: self.host.clone(),
            port: self.port,
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            changed,
            answer,
        };
        tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(Error::Cancelled.into()),
            sent = self.challenges.send(challenge) => sent.map_err(|_| Error::Cancelled)?,
        }
        let approved = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(Error::Cancelled.into()),
            answer = reply => answer.unwrap_or(false),
        };
        if !approved {
            return Ok(false);
        }
        if cancel.is_cancelled() {
            return Err(Error::Cancelled.into());
        }
        self.record_known_host(&key).await?;
        Ok(true)
    }
}

fn client_config() -> Arc<client::Config> {
    Arc::new(client::Config {
        nodelay: true,
        inactivity_timeout: Some(SSH_INACTIVITY_TIMEOUT),
        keepalive_interval: Some(SSH_KEEPALIVE_INTERVAL),
        keepalive_max: SSH_KEEPALIVE_MAX,
        ..Default::default()
    })
}

async fn connect_with_timeout<T, E: Into<anyhow::Error>>(
    timeout: Duration,
    connect: impl Future<Output = Result<T, E>>,
) -> Result<T, Error> {
    tokio::time::timeout(timeout, connect)
        .await
        .map_err(|elapsed| Error::protocol("SSH connection timeout", elapsed))?
        .map_err(|e| Error::protocol("SSH connection", e))
}

async fn close_sftp_and_ssh<H, SftpFut, SshFut>(
    ssh_slot: &Mutex<Option<H>>,
    close_sftp: impl FnOnce() -> SftpFut,
    disconnect_ssh: impl FnOnce(H) -> SshFut,
) -> Result<(), Error>
where
    SftpFut: Future<Output = Result<(), Error>>,
    SshFut: Future<Output = Result<(), Error>>,
{
    let sftp_closed = close_sftp().await;
    let ssh = ssh_slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let ssh_closed = match ssh {
        Some(handle) => disconnect_ssh(handle).await,
        None => Ok(()),
    };
    combine_close_results(sftp_closed, ssh_closed)
}

fn combine_close_results(
    sftp_closed: Result<(), Error>,
    ssh_closed: Result<(), Error>,
) -> Result<(), Error> {
    match (sftp_closed, ssh_closed) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(sftp_error), Err(ssh_error)) => Err(Error::protocol(
            "SFTP and SSH disconnect",
            anyhow::anyhow!("{sftp_error}; {ssh_error}"),
        )),
    }
}

#[cfg(unix)]
async fn authenticate_with_agent(
    ssh: &mut client::Handle<Verifier>,
    user: &str,
) -> Result<bool, Error> {
    let mut agent = keys::agent::client::AgentClient::connect_env()
        .await
        .map_err(|e| Error::protocol("SSH agent", e))?;
    for identity in agent
        .request_identities()
        .await
        .map_err(|e| Error::protocol("SSH agent identities", e))?
    {
        let hash = ssh
            .best_supported_rsa_hash()
            .await
            .map_err(|e| Error::protocol("SSH algorithms", e))?
            .flatten();
        if ssh
            .authenticate_publickey_with(user, identity.public_key().into_owned(), hash, &mut agent)
            .await
            .map_err(|e| Error::protocol("SSH agent authentication", e))?
            .success()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(unix)]
fn resolve_agent_outcome(
    agent_result: Result<bool, Error>,
    has_password: bool,
) -> Result<bool, Error> {
    match agent_result {
        Ok(matched) => Ok(matched),
        Err(_) if has_password => Ok(false),
        Err(err) => Err(err),
    }
}

impl Client {
    pub(super) async fn connect(
        scope: &Scope,
        address: &Address,
        options: ConnectOptions,
        challenges: mpsc::Sender<HostKeyChallenge>,
    ) -> Result<Self, Error> {
        if scope.token().is_cancelled() {
            return Err(Error::Cancelled);
        }
        let verifier = Verifier {
            scope: scope.clone(),
            host: address.host().into(),
            port: address.port(),
            known_hosts: options.known_hosts,
            challenges,
        };
        let config = client_config();
        let mut ssh = match connect_with_timeout(
            SSH_CONNECT_TIMEOUT,
            client::connect(config, (address.host(), address.port()), verifier),
        )
        .await
        {
            Ok(ssh) => ssh,
            Err(_) if scope.token().is_cancelled() => return Err(Error::Cancelled),
            Err(error) => return Err(error),
        };
        let user = address.username();
        let credentials = options.credentials;
        let mut authenticated = false;
        if let Some(path) = credentials.private_key {
            let passphrase = credentials.key_passphrase;
            let key = scope
                .spawn_blocking_named("Load SSH private key", move || {
                    keys::load_secret_key(path, passphrase.as_deref())
                })
                .await
                .map_err(|e| map_task_error("SSH key", e))?
                .map_err(|e| Error::protocol("SSH key", e))?;
            let hash = ssh
                .best_supported_rsa_hash()
                .await
                .map_err(|e| Error::protocol("SSH algorithms", e))?
                .flatten();
            authenticated = ssh
                .authenticate_publickey(&user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(|e| Error::protocol("SSH key authentication", e))?
                .success();
        }
        #[cfg(unix)]
        if !authenticated && std::env::var_os("SSH_AUTH_SOCK").is_some() {
            authenticated = resolve_agent_outcome(
                authenticate_with_agent(&mut ssh, &user).await,
                !credentials.password.is_empty(),
            )?;
        }
        if !authenticated && !credentials.password.is_empty() {
            authenticated = ssh
                .authenticate_password(&user, credentials.password)
                .await
                .map_err(|e| Error::protocol("SSH password authentication", e))?
                .success();
        }
        if !authenticated {
            return Err(Error::Authentication);
        }
        let channel = ssh
            .channel_open_session()
            .await
            .map_err(|e| Error::protocol("SSH channel", e))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| Error::protocol("SFTP subsystem", e))?;
        let files = SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| Error::protocol("SFTP initialization", e))?;
        Ok(Self {
            ssh: Mutex::new(Some(ssh)),
            files,
        })
    }

    fn entry(address: Address, metadata: FileAttributes) -> Entry {
        let kind = if metadata.is_dir() {
            EntryKind::Directory
        } else if metadata.is_symlink() {
            EntryKind::SymbolicLink
        } else if metadata.is_regular() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        Entry {
            name: address.name(),
            address,
            kind,
            size: if kind == EntryKind::File {
                metadata.size
            } else {
                None
            },
            modified: metadata
                .mtime
                .map(|v| UNIX_EPOCH + Duration::from_secs(v as u64)),
        }
    }

    pub(super) async fn list(&self, address: &Address) -> Result<Vec<Entry>, Error> {
        let entries = self
            .files
            .read_dir(address.path())
            .await
            .map_err(|e| Error::protocol("SFTP list", e))?;
        entries
            .map(|entry| {
                let name = entry.file_name();
                // russh-sftp decodes invalid UTF-8 lossily; never address a different file by that name.
                if name.contains(char::REPLACEMENT_CHARACTER) {
                    return Err(Error::Unsupported(
                        "SFTP names that cannot be decoded unambiguously as UTF-8",
                    ));
                }
                Ok(Self::entry(address.child(&name)?, entry.metadata()))
            })
            .collect()
    }

    pub(super) async fn stat(&self, address: &Address) -> Result<Entry, Error> {
        Ok(Self::entry(
            address.clone(),
            self.files
                .symlink_metadata(address.path())
                .await
                .map_err(|e| Error::protocol("SFTP metadata", e))?,
        ))
    }

    pub(super) async fn mkdir(&self, address: &Address) -> Result<(), Error> {
        self.files
            .create_dir(address.path())
            .await
            .map_err(|e| Error::protocol("SFTP mkdir", e))
    }

    pub(super) async fn rename(&self, from: &Address, to: &Address) -> Result<(), Error> {
        // SFTP v3 RENAME refuses an occupied destination; do not use posix-rename's overwrite extension.
        self.files
            .rename(from.path(), to.path())
            .await
            .map_err(|e| Error::protocol("SFTP rename", e))
    }

    pub(super) async fn remove(&self, address: &Address, kind: EntryKind) -> Result<(), Error> {
        let result = if kind == EntryKind::Directory {
            self.files.remove_dir(address.path()).await
        } else {
            self.files.remove_file(address.path()).await
        };
        result.map_err(|e| Error::protocol("SFTP remove", e))
    }

    pub(super) async fn open(
        &self,
        address: &Address,
        create: bool,
    ) -> Result<super::Stream, Error> {
        let flags = if create {
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE
        } else {
            OpenFlags::READ
        };
        let file = self
            .files
            .open_with_flags(address.path(), flags)
            .await
            .map_err(|e| Error::protocol("SFTP open", e))?;
        Ok(super::Stream::sftp(file))
    }

    pub(super) async fn close(&self) -> Result<(), Error> {
        close_sftp_and_ssh(
            &self.ssh,
            || async {
                self.files
                    .close()
                    .await
                    .map_err(|e| Error::protocol("SFTP disconnect", e))
            },
            |handle| async move {
                handle
                    .disconnect(russh::Disconnect::ByApplication, "", "")
                    .await
                    .map_err(|e| Error::protocol("SSH disconnect", e))
            },
        )
        .await
    }
}

#[cfg(test)]
mod tests;
