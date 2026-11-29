//! Check compressed bytes and decoded canvas dimensions before handing images to a viewer.
use image::{ImageFormat, ImageReader};
use std::io::Cursor;

pub(crate) const MAX_RASTER_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const PIXELS_PER_DOCUMENT: u64 = 12 * 1024 * 1024;
const PIXELS_PER_IMAGE: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) struct Raster {
    pub mime: &'static str,
    pub format: ImageFormat,
    pub pixels: u64,
}

pub(crate) fn inspect(bytes: &[u8]) -> Option<Raster> {
    if bytes.len() > MAX_RASTER_BYTES {
        return None;
    }
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let format = reader.format()?;
    let mime = match format {
        ImageFormat::Png => "image/png",
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::Gif => "image/gif",
        ImageFormat::WebP => "image/webp",
        _ => return None,
    };
    let (w, h) = reader.into_dimensions().ok()?;
    let pixels = u64::from(w) * u64::from(h);
    (w != 0 && h != 0 && w <= 8192 && h <= 8192 && pixels <= PIXELS_PER_IMAGE).then_some(Raster {
        mime,
        format,
        pixels,
    })
}
