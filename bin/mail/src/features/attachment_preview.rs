//! Convert attachments to inert, bounded page images. Only raster pixels reach the UI.
mod pdf;
use crate::entities::message::raster;
use anyhow::{Result, bail, ensure};
use gds::service::task_manager::Scope;
use image::{ImageFormat, ImageReader, Limits};
use std::io::Cursor;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Image,
    Pdf,
    Message,
}

pub(crate) fn detected(bytes: &[u8]) -> Option<&'static str> {
    infer::get(&bytes[..bytes.len().min(16 * 1024)]).map(|kind| kind.mime_type())
}

pub(crate) fn kind(declared: &str, bytes: &[u8]) -> Option<Kind> {
    let actual = detected(bytes).unwrap_or(declared);
    match actual {
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" => Some(Kind::Image),
        "application/pdf" => Some(Kind::Pdf),
        "message/rfc822" | "message/global" => Some(Kind::Message),
        _ => None,
    }
}

pub(crate) struct Page {
    pub png: Vec<u8>,
    pub count: u32,
    pub mime: String,
}

pub(crate) fn render(kind: Kind, bytes: &[u8], page: u32, scope: &Scope) -> Result<Page> {
    match kind {
        Kind::Image => {
            ensure!(page == 1, "Image has one page");
            let info = raster::inspect(bytes).ok_or_else(|| {
                anyhow::anyhow!("Unsupported image or image exceeds the preview limits")
            })?;
            let mut reader = ImageReader::with_format(Cursor::new(bytes), info.format);
            let mut limits = Limits::default();
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            limits.max_alloc = Some(64 * 1024 * 1024);
            reader.limits(limits);
            let decoded = reader.decode()?;
            let mut out = Cursor::new(Vec::new());
            decoded
                .thumbnail(1280, 1280)
                .write_to(&mut out, ImageFormat::Png)?;
            Ok(Page {
                png: out.into_inner(),
                count: 1,
                mime: info.mime.into(),
            })
        }
        Kind::Pdf => pdf::render(bytes, page, scope),
        Kind::Message => bail!("An attached email opens in its own document window"),
    }
}

#[cfg(test)]
mod tests;
