//! Run the offscreen WebView for one mounted message. Dropping the UI owner
//! closes the pipes and kills the child, including during a partial frame.
use std::{ffi::OsString, fs, os::unix::fs::PermissionsExt, process::Stdio};

use anyhow::{Context, Result, bail, ensure};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::mpsc,
};

use crate::view_protocol::{Input, Output};

pub(super) enum Update {
    Frame(image::RgbaImage),
    Link(String),
    Selection(String),
    TabLinks { next: bool, previous: bool },
    Cursor { pointer: bool, text: bool },
}

fn program() -> OsString {
    std::env::var_os("GDS_MAIL_SERVO_VIEW")
        .or_else(|| {
            let path = std::env::current_exe()
                .ok()?
                .parent()?
                .join("gds-mail-servo-view");
            path.is_file().then(|| path.into_os_string())
        })
        .unwrap_or_else(|| "gds-mail-servo-view".into())
}

pub(super) async fn read(
    message: &[u8],
    remote: bool,
    mut inputs: mpsc::UnboundedReceiver<Input>,
    updates: mpsc::Sender<Update>,
) -> Result<()> {
    let (document, targets) = crate::presentation::reader_document(message, remote)?;
    let directory = tempfile::Builder::new()
        .prefix("gds-mail-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let path = directory.path().join("message.html");
    fs::write(&path, document)?;
    let mut cmd = Command::new(program());
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"GDS_MAIL_") {
            cmd.env_remove(key);
        }
    }
    let mut child = cmd
        .arg(&path)
        .env("XDG_CACHE_HOME", directory.path())
        .env("XDG_CONFIG_HOME", directory.path())
        .env("XDG_DATA_HOME", directory.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("Cannot start the Servo mail viewer. Launch via examples/mail-reader/run.sh")?;
    let mut stdin = child.stdin.take().context("missing renderer input")?;
    let mut stdout = BufReader::new(child.stdout.take().context("missing renderer output")?);
    let write = async {
        while let Some(event) = inputs.recv().await {
            let mut line = serde_json::to_vec(&event)?;
            line.push(b'\n');
            stdin.write_all(&line).await?;
        }
        Ok::<(), anyhow::Error>(())
    };
    let read = async {
        let mut line = String::new();
        loop {
            line.clear();
            if stdout.read_line(&mut line).await? == 0 {
                bail!("Servo viewer closed");
            }
            let update = match serde_json::from_str::<Output>(&line)? {
                Output::Frame { length } => {
                    ensure!(length <= 128 * 1024 * 1024, "Invalid Servo frame length");
                    let mut bytes = vec![0; length];
                    stdout.read_exact(&mut bytes).await?;
                    let image = tokio::task::spawn_blocking(move || {
                        image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
                            .map(image::DynamicImage::into_rgba8)
                    })
                    .await?
                    .context("Invalid Servo frame")?;
                    Update::Frame(image)
                }
                Output::Link { index } => {
                    let Some(url) = targets.get(index) else {
                        continue;
                    };
                    Update::Link(url.clone())
                }
                Output::Selection { text } => Update::Selection(text),
                Output::TabLinks { next, previous } => Update::TabLinks { next, previous },
                Output::Cursor { pointer, text } => Update::Cursor { pointer, text },
            };
            if updates.send(update).await.is_err() {
                return Ok(());
            }
        }
    };
    let result = tokio::select! {
        result = write => result,
        result = read => result,
        status = child.wait() => { bail!("Servo viewer exited: {}", status?); }
    };
    let _ = child.kill().await;
    result
}
