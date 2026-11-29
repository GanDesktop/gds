//! One Servo engine per mailbox window. Each mounted document has its own
//! WebView and event generation, even when the user switches during a frame.
use std::{ffi::OsString, fs, os::unix::fs::PermissionsExt, process::Stdio, sync::Arc};

use anyhow::{Context, Result, ensure};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout},
    sync::{Mutex, mpsc},
};

use crate::view_protocol::{Command, Input, Output, PageEvent};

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

fn private_dir() -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new()
        .prefix("gds-mail-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?)
}

#[derive(Clone, Default)]
pub(super) struct Renderer(Arc<Mutex<Option<Worker>>>);

struct Packet {
    header: PageEvent<Output>,
    bytes: Vec<u8>,
}

struct Worker {
    child: Child,
    _profile: tempfile::TempDir,
    commands: mpsc::UnboundedSender<PageEvent<Command>>,
    replies: mpsc::Receiver<Result<Packet>>,
    next_page: u64,
}

impl Worker {
    fn start() -> Result<Self> {
        let profile = private_dir()?;
        let mut cmd = tokio::process::Command::new(program());
        for (key, _) in std::env::vars_os() {
            if key.as_encoded_bytes().starts_with(b"GDS_MAIL_") {
                cmd.env_remove(key);
            }
        }
        let mut child = cmd
            .env("XDG_CACHE_HOME", profile.path())
            .env("XDG_CONFIG_HOME", profile.path())
            .env("XDG_DATA_HOME", profile.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context(
                "Cannot start the Servo mail viewer. Launch via examples/mail-reader/run.sh",
            )?;
        let mut stdin = child.stdin.take().context("missing renderer input")?;
        let stdout = child.stdout.take().context("missing renderer output")?;
        let (commands, mut input) = mpsc::unbounded_channel::<PageEvent<Command>>();
        let (output, replies) = mpsc::channel(2);
        // Pipe I/O belongs to the process. A document can be dropped halfway through a PNG.
        tokio::spawn(async move {
            let write = async {
                while let Some(event) = input.recv().await {
                    let mut line = serde_json::to_vec(&event)?;
                    line.push(b'\n');
                    stdin.write_all(&line).await?;
                }
                Ok::<_, anyhow::Error>(())
            };
            let result = tokio::select! {
                result = write => result,
                result = read_packets(stdout, &output) => result,
            };
            if let Err(error) = result {
                let _ = output.send(Err(error)).await;
            }
        });
        Ok(Self {
            child,
            _profile: profile,
            commands,
            replies,
            next_page: 1,
        })
    }
}

async fn read_packets(stdout: ChildStdout, output: &mpsc::Sender<Result<Packet>>) -> Result<()> {
    let mut stdout = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        ensure!(
            stdout.read_line(&mut line).await? != 0,
            "Servo viewer closed"
        );
        let header: PageEvent<Output> = serde_json::from_str(&line)?;
        let mut bytes = Vec::new();
        if let Output::Frame { length } = header.event {
            ensure!(length <= 128 * 1024 * 1024, "Invalid Servo frame length");
            bytes.resize(length, 0);
            stdout.read_exact(&mut bytes).await?;
        }
        if output.send(Ok(Packet { header, bytes })).await.is_err() {
            return Ok(());
        }
    }
}

struct Page<'a> {
    id: u64,
    commands: &'a mpsc::UnboundedSender<PageEvent<Command>>,
}

impl Page<'_> {
    fn send(&self, event: Command) -> Result<()> {
        self.commands
            .send(PageEvent {
                page: self.id,
                event,
            })
            .context("Servo viewer closed")
    }
}

impl Drop for Page<'_> {
    fn drop(&mut self) {
        let _ = self.send(Command::Close);
    }
}

impl Renderer {
    pub(super) async fn read(
        &self,
        message: &[u8],
        remote: bool,
        mut inputs: mpsc::UnboundedReceiver<Input>,
        updates: mpsc::Sender<Update>,
    ) -> Result<()> {
        let (width, height, scale) = loop {
            match inputs.recv().await {
                Some(Input::Resize {
                    width,
                    height,
                    scale,
                }) => break (width, height, scale),
                Some(_) => continue,
                None => return Ok(()),
            }
        };
        let (document, targets) = crate::presentation::reader_document(message, remote)?;
        let directory = private_dir()?;
        let path = directory.path().join("message.html");
        fs::write(&path, document)?;
        let mut slot = self.0.lock().await;
        if let Some(worker) = slot.as_mut()
            && (worker.commands.is_closed() || worker.child.try_wait()?.is_some())
        {
            *slot = None;
        }
        let worker = match &mut *slot {
            Some(worker) => worker,
            None => slot.insert(Worker::start()?),
        };
        let page = Page {
            id: worker.next_page,
            commands: &worker.commands,
        };
        worker.next_page += 1;
        page.send(Command::Open {
            path,
            width,
            height,
            scale,
        })?;
        loop {
            let packet = tokio::select! {
                _ = updates.closed() => break,
                input = inputs.recv() => {
                    let Some(event) = input else { break };
                    page.send(Command::Input(event))?;
                    continue;
                }
                packet = worker.replies.recv() => packet.context("Servo viewer closed")??,
            };
            if packet.header.page != page.id {
                continue;
            }
            let update = match packet.header.event {
                Output::Frame { .. } => {
                    let image = tokio::task::spawn_blocking(move || {
                        image::load_from_memory_with_format(&packet.bytes, image::ImageFormat::Png)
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
                break;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) async fn pid(&self) -> Option<u32> {
        self.0.lock().await.as_ref()?.child.id()
    }
}
