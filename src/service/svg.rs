//! Shared SVG / `.svgz` sniffing, bounded parsing, rendering, and XML text helpers.
//!
//! Used by both `file-inspection` (thumbnails) and `image-engine` (full viewer/editor)
//! as well as `fonts::SvgFonts` text bounds measurement.

use std::{fmt::Write as _, io::Read as _, sync::Arc};

use flate2::bufread::MultiGzDecoder;
use image::RgbaImage;
use resvg::{tiny_skia, usvg};

/// Maximum accepted uncompressed SVG XML payload size (32 MiB).
pub(crate) const MAX_SVG_XML_BYTES: usize = 32 * 1024 * 1024;
const SVG_SNIFF_BYTES: usize = 4 * 1024;

/// Errors returned while decompressing, parsing, or rasterizing an SVG/SVGZ payload.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SvgError {
    #[error("SVG payload ({actual_bytes} bytes) exceeds limit ({limit_bytes} bytes)")]
    TooLarge { limit_bytes: u64, actual_bytes: u64 },
    #[error("SVG pixmap allocation failed for {width}x{height}")]
    AllocationFailed { width: u32, height: u32 },
    #[error("SVG rendering error: {0}")]
    Usvg(#[from] usvg::Error),
}

/// Returns `true` when `bytes` begins with the RFC 1952 gzip magic header (`1F 8B`).
pub(crate) fn is_gzip_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1F, 0x8B])
}

/// Returns `true` when `bytes` begins with an uncompressed SVG XML header/root element.
pub(crate) fn is_svg_bytes(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(SVG_SNIFF_BYTES)]);
    let head = head.trim_start_matches('\u{feff}').trim_start();
    head.starts_with("<svg")
        || ((head.starts_with("<?xml")
            || head.starts_with("<!DOCTYPE")
            || head.starts_with("<!--"))
            && head.contains("<svg"))
}

/// Returns `true` when `bytes` starts with plain SVG XML or a gzip-compressed `.svgz` header
/// whose first decompressed bytes sniff as SVG XML.
pub(crate) fn is_svg_or_svgz_bytes(bytes: &[u8]) -> bool {
    if is_svg_bytes(bytes) {
        return true;
    }
    if !is_gzip_magic(bytes) {
        return false;
    }
    let mut prefix = Vec::with_capacity(SVG_SNIFF_BYTES);
    let mut reader = MultiGzDecoder::new(bytes).take(SVG_SNIFF_BYTES as u64);
    let _ = reader.read_to_end(&mut prefix);
    is_svg_bytes(&prefix)
}

/// Decompresses a gzip-wrapped `.svgz` byte stream, enforcing a strict output cap of `max_bytes`.
pub(crate) fn decompress_svgz_bounded(data: &[u8], max_bytes: usize) -> Result<Vec<u8>, SvgError> {
    if !is_gzip_magic(data) {
        return Err(SvgError::Usvg(usvg::Error::MalformedGZip));
    }
    let limit = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut output = Vec::new();
    let mut reader = MultiGzDecoder::new(data).take(limit);
    reader
        .read_to_end(&mut output)
        .map_err(|_| SvgError::Usvg(usvg::Error::MalformedGZip))?;

    if output.len() > max_bytes {
        return Err(SvgError::TooLarge {
            limit_bytes: max_bytes as u64,
            actual_bytes: output.len() as u64,
        });
    }
    Ok(output)
}

/// Parses plain SVG XML or gzip-compressed `.svgz` bytes with bounded decompression and size caps.
pub(crate) fn parse_tree(
    bytes: &[u8],
    fontdb: Option<Arc<usvg::fontdb::Database>>,
) -> Result<usvg::Tree, SvgError> {
    let mut options = usvg::Options::default();
    if let Some(db) = fontdb {
        options.fontdb = db;
    }
    if is_gzip_magic(bytes) {
        let xml = decompress_svgz_bounded(bytes, MAX_SVG_XML_BYTES)?;
        return Ok(usvg::Tree::from_data(&xml, &options)?);
    }
    if bytes.len() > MAX_SVG_XML_BYTES {
        return Err(SvgError::TooLarge {
            limit_bytes: MAX_SVG_XML_BYTES as u64,
            actual_bytes: bytes.len() as u64,
        });
    }
    Ok(usvg::Tree::from_data(bytes, &options)?)
}

/// Renders an SVG tree to exact pixel dimensions `(width.max(1), height.max(1))` in straight RGBA8.
#[cfg(feature = "image-engine")]
pub(crate) fn render_tree_exact(
    tree: &usvg::Tree,
    width: u32,
    height: u32,
) -> Result<RgbaImage, SvgError> {
    let src = tree.size();
    let src_w = src.width();
    let src_h = src.height();
    if !src_w.is_finite() || !src_h.is_finite() || src_w <= 0.0 || src_h <= 0.0 {
        return Err(SvgError::Usvg(usvg::Error::InvalidSize));
    }
    let out_w = width.max(1);
    let out_h = height.max(1);
    let sx = out_w as f32 / src_w;
    let sy = out_h as f32 / src_h;
    render_tree_with_scale(tree, out_w, out_h, sx, sy)
}

/// Renders an SVG tree uniformly scaled down to fit inside `max_edge` × `max_edge` in straight
/// RGBA8, also returning rounded source dimensions when positive.
#[cfg(feature = "file-inspection")]
pub(crate) fn render_tree_bounded(
    tree: &usvg::Tree,
    max_edge: u32,
) -> Result<(RgbaImage, Option<(u32, u32)>), SvgError> {
    let src = tree.size();
    let source_width = src.width();
    let source_height = src.height();
    if !source_width.is_finite()
        || !source_height.is_finite()
        || source_width <= 0.0
        || source_height <= 0.0
    {
        return Err(SvgError::Usvg(usvg::Error::InvalidSize));
    }
    let scale = (max_edge as f32 / source_width.max(source_height)).min(1.0);
    let scaled_width = source_width * scale;
    let scaled_height = source_height * scale;
    if !scaled_width.is_finite()
        || !scaled_height.is_finite()
        || scaled_width <= 0.0
        || scaled_height <= 0.0
    {
        return Err(SvgError::Usvg(usvg::Error::InvalidSize));
    }
    let width = scaled_width.ceil() as u32;
    let height = scaled_height.ceil() as u32;
    if width == 0 || height == 0 {
        return Err(SvgError::Usvg(usvg::Error::InvalidSize));
    }
    let image = render_tree_with_scale(tree, width, height, scale, scale)?;
    let orig_w = source_width.round() as u32;
    let orig_h = source_height.round() as u32;
    let source_dimensions = (orig_w > 0 && orig_h > 0).then_some((orig_w, orig_h));
    Ok((image, source_dimensions))
}

/// Parses and renders an SVG document scaled so its longest edge matches `target_px`.
#[cfg(feature = "ui")]
pub(crate) fn render_svg_to_edge(bytes: &[u8], target_px: u32) -> Option<RgbaImage> {
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default()).ok()?;
    let size = tree.size();
    let max_edge = size.width().max(size.height());
    if !max_edge.is_finite() || max_edge <= 0.0 {
        return None;
    }
    let scale = target_px as f32 / max_edge;
    let width = (size.width() * scale).round().max(1.0) as u32;
    let height = (size.height() * scale).round().max(1.0) as u32;
    render_tree_with_scale(&tree, width, height, scale, scale).ok()
}

fn render_tree_with_scale(
    tree: &usvg::Tree,
    width: u32,
    height: u32,
    sx: f32,
    sy: f32,
) -> Result<RgbaImage, SvgError> {
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or(SvgError::AllocationFailed { width, height })?;
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(sx, sy),
        &mut pixmap.as_mut(),
    );
    demultiply_rgba_in_place(pixmap.data_mut());
    RgbaImage::from_raw(width, height, pixmap.take())
        .ok_or(SvgError::AllocationFailed { width, height })
}

/// Converts premultiplied RGBA8 pixels into straight-alpha RGBA8 in place.
pub(crate) fn demultiply_rgba_in_place(data: &mut [u8]) {
    for px in data.as_chunks_mut::<4>().0 {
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

pub(crate) fn is_xml10_char(ch: char) -> bool {
    matches!(
        ch,
        '\t' | '\n' | '\r' | '\u{0020}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}'
    )
}

pub(crate) fn escape_xml(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if !is_xml10_char(ch) {
            continue;
        }
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

pub(crate) fn svg_hex(color: [u8; 4]) -> String {
    format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2])
}

pub(crate) fn format_svg_font_family(family: &str) -> String {
    let cleaned: String = family
        .chars()
        .filter(|&ch| !ch.is_control() && is_xml10_char(ch))
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("sans-serif") {
        return "sans-serif".to_owned();
    }
    if let Some(generic) = ["serif", "monospace", "cursive", "fantasy"]
        .into_iter()
        .find(|keyword| trimmed.eq_ignore_ascii_case(keyword))
    {
        return format!("{generic}, sans-serif");
    }
    // Quote custom family names so spaces, leading digits, commas, and punctuation parse as one
    // SVG/CSS family entry, and append `sans-serif` so missing glyphs (e.g. CJK in Latin-only
    // fonts) or unavailable families still fall back to the active sans-serif face.
    if !trimmed.contains('\'') && !trimmed.contains('\\') {
        format!("'{trimmed}', sans-serif")
    } else if !trimmed.contains('"') && !trimmed.contains('\\') {
        format!("\"{trimmed}\", sans-serif")
    } else {
        let mut escaped = String::with_capacity(trimmed.len());
        for ch in trimmed.chars() {
            match ch {
                '\\' => escaped.push_str("\\\\"),
                '\'' => escaped.push_str("\\'"),
                other => escaped.push(other),
            }
        }
        format!("'{escaped}', sans-serif")
    }
}

/// Appends multiline SVG `<text>` elements for `content` positioned at `position`.
pub(crate) fn write_text_svg_elements(
    out: &mut String,
    position: [f32; 2],
    content: &str,
    font_size: f32,
    family: &str,
    color: [u8; 4],
) {
    write_text_svg_elements_styled(out, position, content, font_size, family, color, None);
}

/// Appends multiline SVG `<text>` elements with an optional outer stroke rendered behind fill.
pub(crate) fn write_text_svg_elements_styled(
    out: &mut String,
    position: [f32; 2],
    content: &str,
    font_size: f32,
    family: &str,
    color: [u8; 4],
    outline: Option<([u8; 4], f32)>,
) {
    if content.trim().is_empty()
        || !position[0].is_finite()
        || !position[1].is_finite()
        || !font_size.is_finite()
    {
        return;
    }
    let size = font_size.max(8.0);
    let hex = svg_hex(color);
    let alpha = f32::from(color[3]) / 255.0;
    let family = escape_xml(&format_svg_font_family(family));
    let stroke_attr = outline
        .filter(|(c, w)| c[3] > 0 && w.is_finite() && *w > 0.0)
        .map(|(c, w)| {
            format!(
                " paint-order=\"stroke fill\" stroke=\"{}\" stroke-opacity=\"{:.3}\" stroke-width=\"{w}\" stroke-linejoin=\"round\"",
                svg_hex(c),
                f32::from(c[3]) / 255.0
            )
        })
        .unwrap_or_default();
    for (line_idx, line) in content.split('\n').enumerate() {
        let y = position[1] + size + (line_idx as f32) * size * 1.25;
        let escaped = escape_xml(line);
        let _ = write!(
            out,
            "<text x=\"{}\" y=\"{y}\" font-size=\"{size}\" font-family=\"{family}\" fill=\"{hex}\" fill-opacity=\"{alpha:.3}\"{stroke_attr}>{escaped}</text>",
            position[0]
        );
    }
}

#[cfg(test)]
mod tests;
