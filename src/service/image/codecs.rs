//! Pure-Rust decoders and container sniffers for modern image formats (AVIF, HEIF, JPEG XL).

mod avif;
mod heif;
mod jxl;
#[cfg(test)]
mod tests;

use tokio_util::sync::CancellationToken;

use super::{Error, decode::DecodeLimits, metadata::MetadataBundle, source::Format};

const JXL_NAKED_SIG: [u8; 2] = [0xFF, 0x0A];
const JXL_CONTAINER_SIG: [u8; 12] = [
    0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
];

/// Decoded RGBA8 payload produced by one of the modern codec backends.
pub(crate) struct ModernDecoded {
    pub rgba: image::RgbaImage,
    pub metadata: MetadataBundle,
    pub was_color_managed: bool,
    pub is_preview_downscaled: bool,
}

/// Identifies AVIF, HEIF/HEIC, or JPEG XL payloads from leading container/codestream magic bytes.
pub(crate) fn sniff_modern_format(bytes: &[u8]) -> Option<Format> {
    if is_jxl_signature(bytes) {
        return Some(Format::Jxl);
    }
    sniff_isobmff_brand(bytes)
}

fn is_jxl_signature(bytes: &[u8]) -> bool {
    bytes.starts_with(&JXL_NAKED_SIG) || bytes.starts_with(&JXL_CONTAINER_SIG)
}

fn sniff_isobmff_brand(bytes: &[u8]) -> Option<Format> {
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return None;
    }
    let raw_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let box_end = match raw_size {
        0 => bytes.len(),
        1 => {
            let ext = bytes.get(8..16)?;
            let len = u64::from_be_bytes(ext.try_into().ok()?);
            usize::try_from(len).ok()?.min(bytes.len())
        }
        n if n >= 16 => (n as usize).min(bytes.len()),
        _ => return None,
    };
    let brand_start = if raw_size == 1 { 16 } else { 8 };
    let major = bytes.get(brand_start..brand_start + 4)?;
    let mut saw_generic_mif = false;

    if let Some(fmt) = classify_ftyp_brand(major, &mut saw_generic_mif) {
        return Some(fmt);
    }

    // Compatible brands start after the 4-byte major brand and 4-byte minor version.
    let mut pos = brand_start + 8;
    while pos + 4 <= box_end {
        let brand = &bytes[pos..pos + 4];
        if let Some(fmt) = classify_ftyp_brand(brand, &mut saw_generic_mif) {
            return Some(fmt);
        }
        pos += 4;
    }

    if saw_generic_mif {
        if av1oxide::avif::probe(bytes) {
            return Some(Format::Avif);
        }
        if heic_decoder::probe(bytes).is_ok() {
            return Some(Format::Heif);
        }
    }
    None
}

fn classify_ftyp_brand(brand: &[u8], saw_generic_mif: &mut bool) -> Option<Format> {
    match brand {
        b"avif" | b"avis" => Some(Format::Avif),
        b"heic" | b"heix" | b"hevc" | b"hevx" | b"heif" | b"heim" | b"heis" | b"hevm" | b"hevs" => {
            Some(Format::Heif)
        }
        b"mif1" | b"msf1" | b"miaf" => {
            *saw_generic_mif = true;
            None
        }
        _ => None,
    }
}

/// Probes header metadata for AVIF, HEIF, or JXL without full pixel decoding.
///
/// # Errors
/// Returns [`Error::Codec`], [`Error::DimensionsTooLarge`], [`Error::TooLarge`], or
/// [`Error::UnsupportedFormat`].
pub(crate) fn inspect_modern(
    bytes: &[u8],
    format: Format,
    file_bytes: Option<u64>,
) -> Result<MetadataBundle, Error> {
    match format {
        Format::Avif => avif::inspect(bytes, file_bytes),
        Format::Heif => heif::inspect(bytes, file_bytes),
        Format::Jxl => jxl::inspect(bytes, file_bytes),
        _ => Err(Error::UnsupportedFormat(format.label().to_owned())),
    }
}

/// Decodes AVIF, HEIF, or JXL into straight-alpha sRGB RGBA8 pixels under bounded limits.
///
/// # Errors
/// Returns [`Error::Cancelled`], [`Error::TooLarge`], [`Error::DimensionsTooLarge`],
/// [`Error::Codec`], or [`Error::UnsupportedFormat`].
pub(crate) fn decode_modern(
    bytes: &[u8],
    format: Format,
    preview_edge: Option<u32>,
    limits: DecodeLimits,
    cancel: &CancellationToken,
) -> Result<ModernDecoded, Error> {
    match format {
        Format::Avif => avif::decode(bytes, preview_edge, limits, cancel),
        Format::Heif => heif::decode(bytes, preview_edge, limits, cancel),
        Format::Jxl => jxl::decode(bytes, preview_edge, limits, cancel),
        _ => Err(Error::UnsupportedFormat(format.label().to_owned())),
    }
}

/// Converts premultiplied RGBA8 pixels in place into straight-alpha RGBA8.
pub(crate) fn unpremultiply_rgba8(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else if a < 255 {
            let alpha = u32::from(a);
            let half = alpha / 2;
            px[0] = ((u32::from(px[0]) * 255 + half) / alpha).min(255) as u8;
            px[1] = ((u32::from(px[1]) * 255 + half) / alpha).min(255) as u8;
            px[2] = ((u32::from(px[2]) * 255 + half) / alpha).min(255) as u8;
        }
    }
}

pub(super) fn downscale_if_needed(
    rgba: image::RgbaImage,
    preview_edge: Option<u32>,
) -> (image::RgbaImage, bool) {
    let Some(edge) = preview_edge else {
        return (rgba, false);
    };
    let (w, h) = rgba.dimensions();
    if w.max(h) <= edge {
        return (rgba, false);
    }
    let (tw, th) = super::decode::fit_dimensions(w, h, edge);
    let resized = image::imageops::resize(&rgba, tw, th, image::imageops::FilterType::Triangle);
    (resized, true)
}
