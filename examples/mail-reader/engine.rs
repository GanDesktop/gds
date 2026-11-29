//! A private Servo document shared by the inline preview and the interactive reader.
use std::{
    ffi::OsString, fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Stdio, time::Duration,
};

use anyhow::{Context, Result, anyhow, ensure};
use tempfile::{Builder, TempDir};
use tokio::process::Command;
use url::Url;

pub const PREVIEW_HEIGHT: u32 = 620;

struct Page {
    directory: TempDir,
    url: Url,
}

impl Page {
    fn new(html: &str) -> Result<Self> {
        let directory = Builder::new()
            .prefix("gds-mail-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let path = directory.path().join("message.html");
        fs::write(&path, html)?;
        let url = Url::from_file_path(path).map_err(|()| anyhow!("Invalid document path"))?;
        Ok(Self { directory, url })
    }

    fn command(&self, width: u32, height: u32) -> Command {
        let program = std::env::var_os("GDS_MAIL_SERVO")
            .or_else(|| {
                let executable = std::env::current_exe().ok()?;
                let packaged = executable.parent()?.join("servo-0.8/bin/servoshell");
                packaged.is_file().then(|| packaged.into_os_string())
            })
            .unwrap_or_else(|| OsString::from("servoshell"));
        let mut cmd = Command::new(program);
        for (key, _) in std::env::vars_os() {
            if key.as_encoded_bytes().starts_with(b"GDS_MAIL_") {
                cmd.env_remove(key);
            }
        }
        let profile = self.directory.path().join("profile");
        cmd.arg(format!("--config-dir={}", profile.display()))
            .arg("--device-pixel-ratio=1")
            .arg(format!("--window-size={width}x{height}"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        cmd
    }
}

pub async fn preview(message: &[u8], remote_images: bool, width: u32) -> Result<Vec<u8>> {
    let page = Page::new(&crate::presentation::document(message, remote_images)?)?;
    let output: PathBuf = page.directory.path().join("preview.png");
    let mut cmd = page.command(width, PREVIEW_HEIGHT);
    cmd.arg("--headless")
        .arg("--exit")
        .arg(format!("--screen-size={width}x{PREVIEW_HEIGHT}"))
        .arg("--output")
        .arg(&output)
        .arg(page.url.as_str());
    // No WebDriver port or application listener is needed for preview generation.
    let status = tokio::time::timeout(Duration::from_secs(25), cmd.status())
        .await
        .context("Servo preview timed out")?
        .context("Cannot start Servo. Use examples/mail-reader/run.sh or set GDS_MAIL_SERVO")?;
    ensure!(status.success(), "Servo preview exited with {status}");
    fs::read(output).context("Servo did not produce a preview")
}

pub async fn open(message: &[u8], remote_images: bool, width: u32) -> Result<Option<String>> {
    use tokio::net::TcpListener;
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let token = uuid::Uuid::new_v4();
    let base = Url::parse(&format!("http://{}/{token}/", listener.local_addr()?))?;
    let (html, targets) = crate::presentation::interactive_document(message, remote_images, &base)?;
    let page = Page::new(&html)?;
    let mut child = page
        .command(width, 780)
        .arg(page.url.as_str())
        .spawn()
        .context("Cannot start the interactive Servo reader")?;
    tokio::select! {
        status = child.wait() => {
            let status = status?;
            ensure!(status.success(), "Servo reader exited with {status}");
            Ok(None)
        }
        selected = selected_link(listener, base.path(), &targets) => {
            let url = selected?;
            child.kill().await?;
            Ok(Some(url))
        }
    }
}

// A document click can only select a known target for GDS's native confirmation bar.
async fn selected_link(
    listener: tokio::net::TcpListener,
    prefix: &str,
    targets: &[String],
) -> Result<String> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    loop {
        let (mut stream, _) = listener.accept().await?;
        let mut request = String::new();
        let read = BufReader::new((&mut stream).take(4096));
        let mut read = std::pin::pin!(read);
        if !matches!(
            tokio::time::timeout(Duration::from_secs(2), read.read_line(&mut request)).await,
            Ok(Ok(_))
        ) {
            continue;
        }
        let url = request
            .strip_prefix("GET ")
            .and_then(|r| r.split_once(' '))
            .and_then(|(path, _)| path.strip_prefix(prefix))
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|i| targets.get(i));
        if let Some(url) = url {
            let _ = stream
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(url.to_owned());
        }
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
    }
}
