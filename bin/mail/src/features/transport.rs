//! IMAP reads and SMTP submissions run in the application's blocking task scope.

use std::{
    env,
    io::Write,
    net::IpAddr,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

mod account;
mod diagnostics;
pub(crate) mod ews;
pub(crate) mod graph;
pub(crate) mod jmap;
pub(crate) use diagnostics::probe_connections;
pub(crate) mod actions;
mod archive_body;
pub(crate) use archive_body::archive_message;
pub(crate) mod attachments;
pub(crate) mod junk;
pub(crate) mod rules;
pub(crate) mod sieve;
pub(crate) use account::Account;
mod outbox;
pub(crate) mod pop3;
pub(crate) use outbox::schedule::{
    cancel_scheduled, queue_clouds_with_choice, queue_with_choice, send_scheduled_now,
    service_schedules,
};
pub(crate) use outbox::{
    flush_outbox, observe_outbox, observe_sent, outbox_attempts, outbox_items, queue_message,
    reconcile_delivery, retry_archive, retry_delivery, review_restored, submit_queued,
    submit_via_gmail,
};

mod cache;
use monitor::control::{Control, ReadJob};
pub(crate) mod cloud;
pub(crate) mod download;
pub(crate) mod draft_replica;
pub(crate) mod monitor;
pub(crate) mod quota;
pub(crate) mod roles;
pub(crate) mod server_search;
pub(crate) use cache::{
    PAGE_SIZE, Page, body, body_transfer, clear_bodies, conversation_originals, folders,
    ordered_page, page, purge_received, refresh_folder, set_subscription,
};
#[cfg(test)]
mod tests;

#[derive(Serialize)]
pub struct Outgoing {
    #[serde(skip)]
    pub(crate) protection: crate::entities::protection::Protection,
    pub identity: Option<crate::entities::identity::Identity>,
    pub attachments: Vec<crate::entities::attachment::OutgoingAttachment>,
    pub thread: crate::entities::attachment::ThreadHeaders,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub plain: String,
    pub html: Option<String>,
}

#[derive(Clone, Copy)]
pub(crate) enum Protocol {
    Imap,
    Smtp,
}

impl Protocol {
    pub(super) fn name(self) -> &'static str {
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
    jmap::environment().is_some()
        || env::var_os("GDS_MAIL_IMAP_HOST").is_some_and(|host| !host.is_empty())
}

pub fn outgoing_configured() -> bool {
    jmap::environment().is_some()
        || env::var_os("GDS_MAIL_SMTP_HOST").is_some_and(|host| !host.is_empty())
}

/// Identify the incoming account using the server, effective port and login name.
///
/// # Errors
/// Returns an error for an incomplete or invalid endpoint or username.
pub fn configured_account_key() -> Result<String> {
    if let Some(j) = jmap::environment() {
        return jmap::key(&j, Protocol::Imap);
    }
    Protocol::Imap.account_key()
}

/// Identify the outgoing account without reading its password.
///
/// # Errors
/// Returns an error for an incomplete or invalid endpoint or username.
pub fn configured_sender_key() -> Result<String> {
    if let Some(j) = jmap::environment() {
        return jmap::key(&j, Protocol::Smtp);
    }
    Protocol::Smtp.account_key()
}

/// Authenticate the newly granted token against the named mailbox before the
/// calling account workflow persists it. Never send a message during sign-in.
pub(crate) fn verify_delegated_mailbox(
    settings: &crate::entities::accounts::Settings,
    token: &str,
    route: &crate::shared::network::Route,
) -> Result<()> {
    let mut command =
        Command::new(env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into()));
    if let Some(g) = settings.graph() {
        graph::configure(
            &mut command,
            settings,
            token,
            &g.scopes(),
            "graph-profile-check",
        )?;
        route.configure(&mut command)?;
        worker_command(command, "test-imap", b"{}")?;
        return Ok(());
    }
    Account::set_worker(
        &mut command,
        Protocol::Imap,
        &settings.imap,
        token.to_owned(),
        &settings.from,
    );
    command.env("GDS_MAIL_IMAP_AUTH", "xoauth2");
    route.configure(&mut command)?;
    worker_command(command, "test-imap", b"")?;
    Ok(())
}

fn worker(account: &Account, protocol: Protocol, operation: &str, input: &[u8]) -> Result<Vec<u8>> {
    worker_with_control(account, protocol, operation, input, None)
}

fn worker_with_control(
    account: &Account,
    protocol: Protocol,
    operation: &str,
    input: &[u8],
    control: Option<&Control>,
) -> Result<Vec<u8>> {
    let mut command =
        Command::new(env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into()));
    if let Err(error) = account.configure_worker(&mut command, protocol) {
        if !matches!(operation, "quota" | "sieve") {
            diagnostics::log(operation, Some(&error));
        }
        return Err(error);
    }
    worker_result(command, operation, input, control)
}

pub(super) fn worker_command(command: Command, operation: &str, input: &[u8]) -> Result<Vec<u8>> {
    worker_result(command, operation, input, None)
}

fn worker_result(
    command: Command,
    operation: &str,
    input: &[u8],
    control: Option<&Control>,
) -> Result<Vec<u8>> {
    let result = run_worker(command, operation, input, control);
    if !matches!(operation, "quota" | "sieve") && control.is_none_or(|task| task.check().is_ok()) {
        diagnostics::log(operation, result.as_ref().err());
    }
    result
}

fn run_worker(
    mut command: Command,
    operation: &str,
    input: &[u8],
    control: Option<&Control>,
) -> Result<Vec<u8>> {
    let script = if ews::configured(&command) {
        ews::SCRIPT
    } else if graph::configured(&command) {
        graph::SCRIPT
    } else if jmap::configured(&command) {
        jmap::SCRIPT
    } else if operation == "sieve" {
        concat!(
            "__name__='gds_sieve'\n",
            include_str!("transport/mail_worker.py"),
            "\n",
            include_str!("transport/sieve_worker.py")
        )
    } else if operation == "draft-replica" {
        concat!(
            "__name__='gds_drafts'\n",
            include_str!("transport/mail_worker.py"),
            "\n",
            include_str!("transport/draft_replica/codec.py"),
            "\n",
            include_str!("transport/draft_replica/imap.py")
        )
    } else if operation == "server-search" {
        concat!(
            "__name__='gds_server_search'\n",
            include_str!("transport/mail_worker.py"),
            "\n",
            include_str!("transport/server_search_worker.py")
        )
    } else if matches!(operation, "action" | "folder-action") {
        concat!(
            "__name__='gds_mail_actions'\n",
            include_str!("transport/mail_worker.py"),
            "\n",
            include_str!("transport/actions_worker.py")
        )
    } else if operation == "observe" {
        concat!(
            "__name__='gds_mail_observe'\n",
            include_str!("transport/mail_worker.py"),
            "\n",
            include_str!("transport/monitor/idle.py")
        )
    } else {
        include_str!("transport/mail_worker.py")
    };
    let mut child = command
        .args([
            "-I",
            "-c",
            &crate::shared::network::python(script),
            operation,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Could not start Python 3 for the mailbox connection")?;
    let output = if let Some(task) = control {
        task.output(child, input)?
    } else {
        let input_result = child
            .stdin
            .take()
            .context("Missing mailbox pipe")?
            .write_all(input);
        let output = child.wait_with_output().context("Mailbox worker stopped")?;
        if output.status.success() {
            input_result.context("Could not pass the request to the mailbox worker")?;
        }
        output
    };
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(monitor::failure(
            output.status.code(),
            if message.trim().is_empty() {
                "Mailbox worker failed"
            } else {
                message.trim()
            },
        ));
    }
    Ok(output.stdout)
}

/// Submit one plain/HTML alternative MIME message to its envelope recipients.
///
/// # Errors
/// Reports invalid fields, authentication, rejected recipients or uncertain delivery.
pub fn send_message(
    account: &Account,
    message: &Outgoing,
) -> Result<crate::entities::outbox::Item> {
    let queued = queue_message(account, message, None)?;
    submit_queued(account, queued.id)
}
