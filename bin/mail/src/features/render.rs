//! Paint inert MIME documents into native reader surfaces.
mod blitz;
mod presentation;

use anyhow::Result;
use gds::service::task_manager::Scope;
use std::sync::Arc;
use tokio::sync::mpsc;

pub(crate) use presentation::{document, external_origins, links};

const LINK_BASE: &str = "https://gds-mail-link.invalid/";

#[derive(Clone, Copy)]
pub(crate) enum Pointer {
    Down,
    Move,
    Up,
}

pub(crate) enum Input {
    Resize {
        width: u32,
        height: u32,
        scale: f32,
        zoom: u16,
    },
    Pointer {
        action: Pointer,
        x: f32,
        y: f32,
    },
    Scroll {
        dx: f32,
        dy: f32,
        x: f32,
        y: f32,
    },
    Key {
        key: String,
        shift: bool,
    },
    Copy,
}

pub(crate) enum Update {
    Frame(image::RgbaImage),
    Link(String),
    Selection(String),
}

pub(crate) async fn read(
    scope: Scope,
    message: Arc<[u8]>,
    mut inputs: mpsc::UnboundedReceiver<Input>,
    updates: mpsc::Sender<Update>,
) -> Result<()> {
    while let Some(input) = inputs.recv().await {
        if let Input::Resize {
            width,
            height,
            scale,
            zoom,
        } = input
        {
            return scope
                .spawn_blocking_named("Render mail with Blitz", move || {
                    let document = presentation::reader_document(&message)?;
                    blitz::read(document, width, height, scale, zoom, inputs, updates)
                })
                .await?;
        }
    }
    Ok(())
}
