//! Receiver assertions are used only for mail fetched into the current account.
use crate::{
    entities::{
        message::Message,
        privacy::{Boundary, Store},
    },
    shared::data::data_dir,
};
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{
    io::Write,
    process::{Command, Stdio},
};

pub(crate) fn store() -> Result<Store> {
    Store::open(&data_dir()?.join("privacy.sqlite3"))
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Report {
    pub methods: Vec<String>,
    pub aligned_domain: Option<String>,
}
pub(crate) fn verified(report: Option<&Report>, message: &Message) -> bool {
    message.remote_id.is_some()
        && message.body_cached
        && message.identity.concerns.is_empty()
        && message
            .identity
            .domain
            .as_ref()
            .is_some_and(|d| report.and_then(|r| r.aligned_domain.as_ref()) == Some(d))
}
pub(crate) fn validate(pin: &Boundary) -> Result<()> {
    let out = run(&[], pin, true)?;
    ensure!(
        out.status.success(),
        "Invalid receiver RSA public key or verifier unavailable"
    );
    Ok(())
}
pub(crate) fn verify(raw: &[u8], pin: &Boundary) -> Result<Option<Report>> {
    let result = run(raw, pin, false)?;
    ensure!(
        result.status.success(),
        "Receiver signature verifier unavailable"
    );
    Ok(serde_json::from_slice(&result.stdout)?)
}
fn run(raw: &[u8], pin: &Boundary, check: bool) -> Result<std::process::Output> {
    let mut cmd =
        Command::new(std::env::var_os("GDS_MAIL_AUTH_PYTHON").unwrap_or_else(|| "python3".into()));
    // Python isolated mode ignores user packages and PYTHONPATH. The verifier uses an in-memory key lookup.
    cmd.args(["-I", "-B", "-c", include_str!("privacy/verify.py")]);
    if check {
        cmd.arg("check-key");
    }
    let mut child = cmd
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut pipe = child.stdin.take().expect("piped input");
    let write = (|| -> Result<()> {
        serde_json::to_writer(&mut pipe, pin)?;
        pipe.write_all(b"\n")?;
        pipe.write_all(raw)?;
        Ok(())
    })();
    drop(pipe);
    let result = child.wait_with_output()?;
    if result.status.success() {
        write?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
