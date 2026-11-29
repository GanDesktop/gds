//! Synchronous operations for the demo's blocking task scope.
use std::{
    env,
    io::Write,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

pub struct Inbox {
    /// Complete EML messages, in descending mailbox UID order.
    pub messages: Vec<Vec<u8>>,
    /// Messages in the requested window that disappeared or exceeded a byte limit.
    pub skipped: usize,
}

#[derive(Serialize)]
pub struct Outgoing {
    pub to: String,
    pub subject: String,
    pub plain: String,
    pub html: Option<String>,
}

pub fn incoming_configured() -> bool {
    env::var_os("GDS_MAIL_IMAP_HOST").is_some_and(|host| !host.is_empty())
}

pub fn outgoing_configured() -> bool {
    env::var_os("GDS_MAIL_SMTP_HOST").is_some_and(|host| !host.is_empty())
}

fn worker(operation: &str, input: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut child =
        Command::new(env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into()))
            .args([
                "-I",
                "-c",
                include_str!("transport/mail_worker.py"),
                operation,
            ])
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Could not start Python 3 for the mailbox connection")?;
    let input_result = if let Some(bytes) = input {
        child
            .stdin
            .take()
            .context("Missing compose pipe")?
            .write_all(bytes)
    } else {
        Ok(())
    };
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
    input_result.context("Could not pass the compose draft to the mailbox worker")?;
    Ok(output.stdout)
}

fn next_word(bytes: &mut &[u8]) -> Result<usize> {
    let (word, remaining) = bytes
        .split_at_checked(4)
        .context("Invalid mailbox worker response")?;
    *bytes = remaining;
    Ok(u32::from_be_bytes(word.try_into()?) as usize)
}

/// Read the newest INBOX messages without changing their Seen flag.
///
/// # Errors
/// Reports configuration, connection, authentication or mailbox failures.
pub fn fetch_inbox() -> Result<Inbox> {
    let response = worker("fetch", None)?;
    let mut bytes = response.as_slice();
    let skipped = next_word(&mut bytes)?;
    let mut messages = Vec::new();
    while !bytes.is_empty() {
        let length = next_word(&mut bytes)?;
        ensure!(length > 0, "Empty mailbox worker frame");
        let (message, remaining) = bytes
            .split_at_checked(length)
            .context("Truncated mailbox worker frame")?;
        messages.push(message.to_vec());
        bytes = remaining;
    }
    Ok(Inbox { messages, skipped })
}

/// Submit one plain/HTML alternative MIME message to the configured SMTP server.
///
/// # Errors
/// Reports invalid compose fields, configuration, authentication or SMTP failure.
pub fn send_message(message: &Outgoing) -> Result<()> {
    let input = serde_json::to_vec(message)?;
    worker("send", Some(&input)).map(|_| ())
}
