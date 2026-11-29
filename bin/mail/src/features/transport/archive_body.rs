//! Spool a full server original to disk, independently of the interactive reader size limit.
use super::{Account, Protocol};
use crate::{entities::inbox::Store, shared::data::database_path};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
    env,
    io::Write,
    process::{Command, Stdio},
};
use tempfile::NamedTempFile;

pub(crate) fn spool(
    account: &Account,
    folder: &str,
    epoch: u32,
    uid: u32,
    online: bool,
) -> Result<NamedTempFile> {
    let mut file = NamedTempFile::new()?;
    if let Some(raw) =
        Store::open(&database_path()?)?.raw_body(&account.incoming_key()?, folder, epoch, uid)?
    {
        file.write_all(&raw)?;
        return Ok(file);
    }
    ensure!(
        online,
        "The original has not been downloaded. Reconnect to save it locally."
    );
    let mut command =
        Command::new(env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into()));
    account.configure_worker(&mut command, Protocol::Imap)?;
    let script = concat!(
        "__name__='gds_mail_archive'\n",
        include_str!("mail_worker.py"),
        "\n",
        include_str!("archive_body.py")
    );
    let mut child = command
        .args(["-I", "-c", &crate::shared::network::python(script)])
        .stdin(Stdio::piped())
        .stdout(file.as_file().try_clone()?)
        .stderr(Stdio::piped())
        .spawn()
        .context("Cannot download the archive original")?;
    let request = serde_json::to_vec(&json!({"folder":folder,"epoch":epoch,"uid":uid}))?;
    let sent = child
        .stdin
        .take()
        .context("Missing archive pipe")?
        .write_all(&request);
    let result = child.wait_with_output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr).trim()
    );
    sent?;
    Ok(file)
}
