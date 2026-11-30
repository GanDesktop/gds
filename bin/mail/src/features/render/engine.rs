//! One Servo engine per GUI application. Each mounted document has its own
//! WebView and event generation, even when the user switches during a frame.
use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    os::unix::fs::PermissionsExt,
    process::Stdio,
    sync::{Arc, Mutex as StdMutex, PoisonError},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use gds::service::task_manager::Scope;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout},
    sync::{Mutex, mpsc, oneshot, watch},
};

use crate::shared::view_protocol::{Command, Input, Output, PageEvent};

pub(crate) enum Update {
    Frame(image::RgbaImage),
    ToolsReady,
    Found {
        revision: u64,
        current: usize,
        total: usize,
    },
    Picture(crate::features::message_files::Export),
    Link(String),
    Selection(String),
    TabLinks {
        next: bool,
        previous: bool,
    },
    Cursor {
        pointer: bool,
        text: bool,
    },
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

#[derive(Clone)]
pub(crate) struct Renderer {
    tasks: Scope,
    engine: Arc<Mutex<Engine>>,
}

#[derive(Default)]
struct Engine {
    worker: Option<Worker>,
    stopped: bool,
}

// Each reader consumes its own events. A slow reader may skip intermediate
// frames, but cannot block another reader or lose a link/selection event.
struct Destination {
    frames: watch::Sender<Arc<Vec<u8>>>,
    events: mpsc::UnboundedSender<Result<Output>>,
}
type Destinations = Arc<StdMutex<HashMap<u64, Destination>>>;

struct Worker {
    child: Child,
    _profile: tempfile::TempDir,
    close_input: Option<oneshot::Sender<()>>,
    commands: mpsc::UnboundedSender<PageEvent<Command>>,
    destinations: Destinations,
    next_page: u64,
}

impl Worker {
    fn start(tasks: &Scope) -> Result<Self> {
        let profile = private_dir()?;
        let mut cmd = tokio::process::Command::new(program());
        cmd.env_clear();
        // Only graphics, fonts, locale and runtime lookup reach the document process.
        for key in [
            "PATH",
            "LD_LIBRARY_PATH",
            "LIBGL_DRIVERS_PATH",
            "__EGL_VENDOR_LIBRARY_FILENAMES",
            "LIBGL_ALWAYS_SOFTWARE",
            "MESA_LOADER_DRIVER_OVERRIDE",
            "EGL_PLATFORM",
            "FONTCONFIG_PATH",
            "FONTCONFIG_FILE",
            "XDG_DATA_DIRS",
            "XDG_RUNTIME_DIR",
            "WAYLAND_DISPLAY",
            "DISPLAY",
            "LANG",
            "LANGUAGE",
            "LC_ALL",
            "LC_CTYPE",
            "TZ",
        ] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        let mut child = cmd
            .env("HOME", profile.path())
            .env("XDG_CACHE_HOME", profile.path())
            .env("XDG_CONFIG_HOME", profile.path())
            .env("XDG_DATA_HOME", profile.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("Cannot start the Servo mail viewer")?;
        let mut stdin = child.stdin.take().context("missing renderer input")?;
        let stdout = child.stdout.take().context("missing renderer output")?;
        let (commands, mut input) = mpsc::unbounded_channel::<PageEvent<Command>>();
        let (close_input, closed) = oneshot::channel();
        let destinations = Destinations::default();
        let outputs = destinations.clone();
        // Pipe I/O belongs to the process. A document can be dropped halfway through a PNG.
        drop(
            tasks.spawn_cancellable_named("Route Servo page events", async move {
                let write = async {
                    while let Some(event) = input.recv().await {
                        let mut line = serde_json::to_vec(&event)?;
                        line.push(b'\n');
                        stdin.write_all(&line).await?;
                    }
                    Ok::<_, anyhow::Error>(())
                };
                let result = tokio::select! {
                    _ = closed => Ok(()),
                    result = write => result,
                    result = read_packets(stdout, &outputs) => result,
                };
                drop(input);
                if let Err(error) = result {
                    for (_, destination) in outputs
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .drain()
                    {
                        let _ = destination.events.send(Err(anyhow::anyhow!("{error:#}")));
                    }
                }
            }),
        );
        Ok(Self {
            child,
            _profile: profile,
            close_input: Some(close_input),
            commands,
            destinations,
            next_page: 1,
        })
    }

    async fn stop(&mut self) -> Result<()> {
        // EOF is the viewer's shutdown request. Keep its private profile until it exits.
        self.close_input.take();
        self.destinations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        if let Ok(status) = tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await {
            status.context("Wait for the Servo mail viewer")?;
        } else {
            self.child
                .kill()
                .await
                .context("Stop and reap the Servo mail viewer")?;
        }
        Ok(())
    }
}

async fn read_packets(stdout: ChildStdout, outputs: &Destinations) -> Result<()> {
    let mut stdout = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        ensure!(
            stdout.read_line(&mut line).await? != 0,
            "Servo viewer closed"
        );
        let PageEvent { page, event } = serde_json::from_str(&line)?;
        if let Output::Frame { length } = event {
            ensure!(length <= 128 * 1024 * 1024, "Invalid Servo frame length");
            let mut bytes = vec![0; length];
            stdout.read_exact(&mut bytes).await?;
            if let Some(destination) = outputs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&page)
            {
                destination.frames.send_replace(Arc::new(bytes));
            }
        } else if let Some(destination) = outputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&page)
        {
            let _ = destination.events.send(Ok(event));
        }
    }
}

struct Page {
    id: u64,
    commands: mpsc::UnboundedSender<PageEvent<Command>>,
    destinations: Destinations,
    frames: watch::Receiver<Arc<Vec<u8>>>,
    events: mpsc::UnboundedReceiver<Result<Output>>,
}

impl Page {
    fn new(worker: &mut Worker) -> Self {
        let id = worker.next_page;
        worker.next_page += 1;
        let (frames_tx, frames) = watch::channel(Arc::default());
        let (events_tx, events) = mpsc::unbounded_channel();
        worker
            .destinations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                id,
                Destination {
                    frames: frames_tx,
                    events: events_tx,
                },
            );
        Self {
            id,
            frames,
            events,
            commands: worker.commands.clone(),
            destinations: worker.destinations.clone(),
        }
    }

    fn send(&self, event: Command) -> Result<()> {
        self.commands
            .send(PageEvent {
                page: self.id,
                event,
            })
            .context("Servo viewer closed")
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.destinations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
        let _ = self.send(Command::Close);
    }
}

impl Renderer {
    pub(crate) fn new(tasks: Scope) -> Self {
        Self {
            tasks,
            engine: Arc::default(),
        }
    }

    async fn worker<'a>(&self, engine: &'a mut Engine) -> Result<&'a mut Worker> {
        ensure!(!engine.stopped, "The mail renderer has shut down");
        if let Some(worker) = &mut engine.worker
            && (worker.commands.is_closed() || worker.child.try_wait()?.is_some())
        {
            worker.stop().await?;
            engine.worker = None;
        }
        match &mut engine.worker {
            Some(worker) => Ok(worker),
            slot @ None => Ok(slot.insert(Worker::start(&self.tasks)?)),
        }
    }

    pub(crate) async fn warm_up(&self) -> Result<()> {
        if super::blitz::enabled() {
            return Ok(());
        }
        self.worker(&mut *self.engine.lock().await).await?;
        Ok(())
    }

    pub(crate) async fn shutdown(&self) -> Result<()> {
        let mut engine = self.engine.lock().await;
        engine.stopped = true;
        if let Some(worker) = &mut engine.worker {
            worker.stop().await?;
            engine.worker = None;
        }
        Ok(())
    }

    pub(crate) async fn read(
        &self,
        message: &[u8],
        remote: bool,
        mut inputs: mpsc::UnboundedReceiver<Input>,
        updates: mpsc::Sender<Update>,
    ) -> Result<()> {
        let (width, height, scale, zoom) = loop {
            match inputs.recv().await {
                Some(Input::Resize {
                    width,
                    height,
                    scale,
                    zoom,
                }) => break (width, height, scale, zoom),
                Some(_) => continue,
                None => return Ok(()),
            }
        };
        let document = super::presentation::reader_document(message, remote)?;
        if super::blitz::enabled() {
            return self
                .tasks
                .spawn_blocking_named("Render mail with Blitz", move || {
                    super::blitz::read(document, width, height, scale, zoom, inputs, updates)
                })
                .await?;
        }
        let directory = private_dir()?;
        let path = directory.path().join("message.html");
        fs::write(&path, document.html)?;
        let mut page = Page::new(self.worker(&mut *self.engine.lock().await).await?);
        page.send(Command::Open {
            path,
            width,
            height,
            scale,
            zoom,
            document_tools: true,
        })?;
        loop {
            let update = tokio::select! {
                _ = updates.closed() => break,
                input = inputs.recv() => {
                    let Some(event) = input else { break };
                    page.send(Command::Input(event))?;
                    continue;
                }
                changed = page.frames.changed() => {
                    changed.context("Servo viewer closed")?;
                    let bytes = Arc::clone(&page.frames.borrow_and_update());
                    let image = self.tasks.spawn_blocking_named("Decode Servo frame", move || {
                        image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
                            .map(image::DynamicImage::into_rgba8)
                    }).await?.context("Invalid Servo frame")?;
                    Update::Frame(image)
                }
                event = page.events.recv() => match event.context("Servo viewer closed")?? {
                    Output::Frame { .. } => bail!("Unexpected frame on Servo event queue"),
                    Output::DocumentTools => Update::ToolsReady,
                    Output::Found {revision,current,total} => Update::Found {revision,current,total},
                    Output::Picture {index} => {
                        let Some(file) = document.pictures.get(index).and_then(super::presentation::Picture::export) else { continue; };
                        Update::Picture(file)
                    }
                    Output::Link { index } => {
                        let Some(url) = document.links.get(index) else {
                            continue;
                        };
                        Update::Link(url.clone())
                    }
                    Output::Selection { text } => Update::Selection(text),
                    Output::TabLinks { next, previous } => Update::TabLinks { next, previous },
                    Output::Cursor { pointer, text } => Update::Cursor { pointer, text },
                },
            };
            if updates.send(update).await.is_err() {
                break;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) async fn pid(&self) -> Option<u32> {
        self.engine.lock().await.worker.as_ref()?.child.id()
    }
}
