//! Paint inert MIME documents into native reader surfaces.
mod blitz;
mod presentation;
mod remote_images;

use anyhow::Result;
use gds::service::task_manager::Scope;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::mpsc;

use crate::shared::network::Route;
pub(crate) use blitz::MAX_TILE_DIM;
pub(crate) use presentation::{document, external_origins, links};

const LINK_BASE: &str = "https://gds-mail-link.invalid/";
pub(super) const IMAGE_BASE: &str = "https://gds-mail-image.invalid/";

#[derive(Clone, Default)]
pub(crate) struct Options {
    pub remote_images: bool,
    pub route: Option<Route>,
}

#[derive(Clone, Copy)]
pub(crate) enum Pointer {
    Down,
    Move,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CanvasTheme {
    pub dark: bool,
    pub background: [u8; 3],
    pub foreground: [u8; 3],
    pub link: [u8; 3],
}

impl CanvasTheme {
    pub(crate) const LIGHT_PAPER: Self = Self {
        dark: false,
        background: [255, 255, 255],
        foreground: [0x20, 0x21, 0x24],
        link: [0x14, 0x54, 0xa2],
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PaintSlice {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

pub(crate) struct RenderedFrame {
    pub image: image::RgbaImage,
    /// Origin of `image` inside the full HTML document, in device pixels.
    pub offset_x: u32,
    pub offset_y: u32,
    /// Display HiDPI scale factor used to rasterize `image`.
    pub scale: f32,
    /// Full HTML document width in host CSS pixels (zoom applied).
    pub content_width: f32,
    /// Full HTML document height in host CSS pixels (zoom applied).
    pub content_height: f32,
    /// Document width in host CSS pixels only when the document genuinely overflowed its
    /// layout viewport horizontally; `None` for fluid documents that fit their layout width.
    pub overflow_width: Option<f32>,
    /// Effective RGB canvas background painted behind the document (`LIGHT_PAPER` or dark surface).
    pub background: [u8; 3],
}

pub(crate) enum Input {
    Resize {
        width: u32,
        height: u32,
        scale: f32,
        zoom: u16,
        theme: CanvasTheme,
        slice: Option<PaintSlice>,
    },
    Slice(PaintSlice),
    Pointer {
        action: Pointer,
        x: f32,
        y: f32,
    },
    PointerLeave,
    #[cfg(test)]
    Scroll {
        dx: f32,
        dy: f32,
        x: f32,
        y: f32,
    },
    #[cfg(test)]
    Key {
        key: String,
        shift: bool,
    },
    Copy,
}

pub(crate) enum Update {
    Frame(RenderedFrame),
    Cursor(&'static str),
    Link(String),
    Selection(String),
}

struct ShutdownGuard {
    tx: mpsc::UnboundedSender<blitz::Event>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for ShutdownGuard {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        let _ = self.tx.send(blitz::Event::Shutdown);
    }
}

pub(crate) async fn read(
    scope: Scope,
    message: Arc<[u8]>,
    options: Options,
    mut inputs: mpsc::UnboundedReceiver<Input>,
    updates: mpsc::Sender<Update>,
) -> Result<()> {
    while let Some(input) = inputs.recv().await {
        if let Input::Resize {
            width,
            height,
            scale,
            zoom,
            theme,
            slice,
        } = input
        {
            let (merged_tx, merged_rx) = mpsc::unbounded_channel();
            let cancelled = Arc::new(AtomicBool::new(false));
            // Always wake and terminate the blocking Blitz worker even when this future is
            // cancelled/dropped on window close, since Blitz retains a sender clone for
            // asynchronous resource callbacks.
            let _shutdown_guard = ShutdownGuard {
                tx: merged_tx.clone(),
                cancelled: Arc::clone(&cancelled),
            };
            let worker_tx = merged_tx.clone();
            let worker_cancelled = Arc::clone(&cancelled);
            let fetch_scope = scope.clone();
            let allow_remote = options.remote_images;
            let route = options.route;
            let worker = scope.spawn_blocking_named("Render mail with Blitz", move || {
                let document = presentation::reader_document_with_remote(&message, allow_remote)?;
                blitz::read_session(
                    document,
                    blitz::ViewportInit {
                        width,
                        height,
                        scale,
                        zoom,
                        theme,
                        slice,
                    },
                    allow_remote.then(|| blitz::RemoteContext {
                        scope: fetch_scope,
                        route: route.unwrap_or_default(),
                        cancelled: worker_cancelled,
                    }),
                    merged_rx,
                    worker_tx,
                    updates,
                )
            });
            let mut worker = std::pin::pin!(worker);
            loop {
                tokio::select! {
                    result = &mut worker => {
                        return result?;
                    }
                    event = inputs.recv() => {
                        match event {
                            Some(input) => {
                                if merged_tx.send(blitz::Event::Input(input)).is_err() {
                                    break;
                                }
                            }
                            None => {
                                cancelled.store(true, Ordering::Relaxed);
                                let _ = merged_tx.send(blitz::Event::Shutdown);
                                break;
                            }
                        }
                    }
                }
            }
            return worker.await?;
        }
    }
    Ok(())
}
