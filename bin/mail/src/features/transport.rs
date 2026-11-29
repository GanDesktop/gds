//! IMAP reads and SMTP submissions run in the application's blocking task scope.

use std::{
    env,
    io::Write,
    net::IpAddr,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

use crate::entities::inbox::RawMessage;

mod cache;
pub(crate) use cache::{Page, load as load_cached, refresh, synchronize};
#[cfg(test)]
mod tests;

pub struct Inbox {
    pub account_key: String,
    pub folder: String,
    pub uid_validity: u32,
    /// SELECT's total, including mail outside the bounded fetch window.
    pub mailbox_count: u32,
    pub messages: Vec<RawMessage>,
    pub skipped: usize,
}

#[derive(Serialize)]
pub struct Outgoing {
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub plain: String,
    pub html: Option<String>,
}

#[derive(Clone, Copy)]
enum Protocol {
    Imap,
    Smtp,
}

impl Protocol {
    fn name(self) -> &'static str {
        match self {
            Self::Imap => "IMAP",
            Self::Smtp => "SMTP",
        }
    }

    fn account_key(self) -> Result<String> {
        let prefix = format!("GDS_MAIL_{}", self.name());
        let host = env::var(format!("{prefix}_HOST")).context("Set the mail server hostname")?;
        let mode = env::var(format!("{prefix}_SECURITY")).unwrap_or_else(|_| "tls".into());
        let mode = mode.trim().to_ascii_lowercase();
        let default = match (self, mode.as_str()) {
            (Self::Imap, "tls") => 993,
            (Self::Imap, "starttls" | "plain-local") => 143,
            (Self::Smtp, "tls") => 465,
            (Self::Smtp, "starttls") => 587,
            (Self::Smtp, "plain-local") => 25,
            _ => bail!("Invalid mail server security mode"),
        };
        let port = match env::var(format!("{prefix}_PORT")) {
            Ok(value) => value.trim().parse().context("Invalid mail server port")?,
            Err(env::VarError::NotPresent) => default,
            Err(error) => return Err(error.into()),
        };
        let username = env::var(format!("{prefix}_USER"))
            .or_else(|_| env::var("GDS_MAIL_USER"))
            .context("Set the mailbox username")?;
        self.identity(&host, port, &username)
    }

    fn identity(self, host: &str, port: u16, username: &str) -> Result<String> {
        let host = host.trim().trim_end_matches('.');
        ensure!(
            !host.is_empty() && port != 0,
            "Invalid mail server endpoint"
        );
        ensure!(!username.is_empty(), "Set the mailbox username");
        let host = host
            .parse::<IpAddr>()
            .map_or_else(|_| host.to_ascii_lowercase(), |ip| ip.to_string());
        // Tuple boundaries keep usernames containing punctuation distinct. The server owns
        // the username's case semantics. Password rotation must preserve local identity.
        Ok(serde_json::to_string(&(self.name(), host, port, username))?)
    }
}

pub fn incoming_configured() -> bool {
    env::var_os("GDS_MAIL_IMAP_HOST").is_some_and(|host| !host.is_empty())
}

pub fn outgoing_configured() -> bool {
    env::var_os("GDS_MAIL_SMTP_HOST").is_some_and(|host| !host.is_empty())
}

/// Identify the incoming account using the server, effective port and login name.
///
/// # Errors
/// Returns an error for an incomplete or invalid endpoint or username.
pub fn configured_account_key() -> Result<String> {
    Protocol::Imap.account_key()
}

/// Identify the outgoing account without reading its password.
///
/// # Errors
/// Returns an error for an incomplete or invalid endpoint or username.
pub fn configured_sender_key() -> Result<String> {
    Protocol::Smtp.account_key()
}

fn worker(operation: &str, input: &[u8]) -> Result<Vec<u8>> {
    let mut child =
        Command::new(env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into()))
            .args([
                "-I",
                "-c",
                include_str!("transport/mail_worker.py"),
                operation,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Could not start Python 3 for the mailbox connection")?;
    let input_result = child
        .stdin
        .take()
        .context("Missing mailbox pipe")?
        .write_all(input);
    let output = child.wait_with_output().context("Mailbox worker stopped")?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        bail!(
            "{}",
            if message.trim().is_empty() {
                "Mailbox worker failed"
            } else {
                message.trim()
            }
        );
    }
    input_result.context("Could not pass the request to the mailbox worker")?;
    Ok(output.stdout)
}

fn word(bytes: &mut &[u8]) -> Result<u32> {
    let (word, remaining) = bytes
        .split_at_checked(4)
        .context("Invalid mailbox worker response")?;
    *bytes = remaining;
    Ok(u32::from_be_bytes(word.try_into()?))
}

impl Inbox {
    fn decode(account_key: String, folder: String, mut bytes: &[u8]) -> Result<Self> {
        let uid_validity = word(&mut bytes)?;
        ensure!(uid_validity != 0, "Missing IMAP UIDVALIDITY");
        let mailbox_count = word(&mut bytes)?;
        let skipped = word(&mut bytes)?;
        let mut messages = Vec::new();
        let mut previous = None;
        while !bytes.is_empty() {
            let uid = word(&mut bytes)?;
            ensure!(
                uid != 0 && previous.is_none_or(|last| uid < last),
                "Invalid mailbox UID order"
            );
            let length = word(&mut bytes)? as usize;
            ensure!(length > 0, "Empty mailbox worker frame");
            let (message, remaining) = bytes
                .split_at_checked(length)
                .context("Truncated mailbox worker frame")?;
            messages.push(RawMessage {
                uid,
                raw: message.to_vec(),
            });
            bytes = remaining;
            previous = Some(uid);
        }
        ensure!(
            skipped <= mailbox_count && messages.len() <= (mailbox_count - skipped) as usize,
            "Invalid mailbox count"
        );
        Ok(Self {
            account_key,
            folder,
            uid_validity,
            mailbox_count,
            messages,
            skipped: skipped as usize,
        })
    }
}

/// Read the newest INBOX messages without marking them as seen.
///
/// # Errors
/// Reports configuration, connection, authentication or mailbox failures.
pub fn fetch_inbox() -> Result<Inbox> {
    fetch_folder("INBOX")
}

/// Read a snapshot of the newest messages in a UTF-8 mailbox name.
///
/// # Errors
/// Reports configuration, connection, authentication or mailbox failures.
pub fn fetch_folder(folder: &str) -> Result<Inbox> {
    let account_key = configured_account_key()?;
    let folder = if folder.eq_ignore_ascii_case("INBOX") {
        "INBOX"
    } else {
        folder
    };
    let response = worker("fetch", &serde_json::to_vec(folder)?)?;
    Inbox::decode(account_key, folder.into(), &response)
}

/// Submit one plain/HTML alternative MIME message to its envelope recipients.
///
/// # Errors
/// Reports invalid fields, authentication, rejected recipients or uncertain delivery.
pub fn send_message(message: &Outgoing) -> Result<()> {
    worker("send", &serde_json::to_vec(message)?).map(|_| ())
}
