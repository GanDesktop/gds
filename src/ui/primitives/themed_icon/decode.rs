//! Bounded raster PNG/SVG decoding and `*-symbolic.svg` color normalization.

use std::{io::Cursor, path::Path};

use image::{
    DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use zgui::vocab::SharedString;
use zgui_image::ImageBytes;

use crate::{
    appearance::icon_theme::IconFormat,
    persistence::regular_file::{self, SymlinkPolicy},
};

const MAX_ICON_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SYMBOLIC_SVG_BYTES: u64 = 256 * 1024;
const MAX_DECODE_BYTES: u64 = 16 * 1024 * 1024;

pub(super) fn bucket_raster_px(logical_size: f32) -> u32 {
    if logical_size <= 24.0 {
        64
    } else if logical_size <= 48.0 {
        128
    } else {
        256
    }
}

fn read_bounded(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let read = regular_file::read_bounded(path, limit, SymlinkPolicy::Follow).ok()?;
    (!read.contents.is_empty()).then_some(read.contents)
}

pub(super) enum LocalDecoded {
    Raster(ImageBytes),
    SymbolicSvg(SharedString),
}

pub(super) fn decode_local_icon(path: &Path, raster_px: u32) -> Option<LocalDecoded> {
    let is_svg = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"));
    if is_svg {
        let is_symbolic = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                let lower = name.to_ascii_lowercase();
                lower.ends_with("-symbolic.svg")
            });
        if is_symbolic && let Some(svg) = decode_symbolic_svg(path) {
            return Some(LocalDecoded::SymbolicSvg(svg));
        }
        let bytes = read_bounded(path, MAX_ICON_FILE_BYTES)?;
        return rasterize_svg_bytes(&bytes, raster_px).map(LocalDecoded::Raster);
    }

    let bytes = read_bounded(path, MAX_ICON_FILE_BYTES)?;
    let reader = ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let format = reader.format()?;
    let mut reader = reader;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let decoder = reader.into_decoder().ok()?;
    if decoder.total_bytes() > MAX_DECODE_BYTES {
        return None;
    }
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    if format == ImageFormat::Png && w <= raster_px && h <= raster_px {
        drop(decoder);
        return Some(LocalDecoded::Raster(ImageBytes::new(bytes)));
    }
    let resized = DynamicImage::from_decoder(decoder)
        .ok()?
        .thumbnail(raster_px, raster_px)
        .to_rgba8();
    encode_rgba_png(&resized).map(LocalDecoded::Raster)
}

pub(super) fn decode_raster_icon(
    path: &Path,
    format: IconFormat,
    raster_px: u32,
) -> Option<ImageBytes> {
    let bytes = read_bounded(path, MAX_ICON_FILE_BYTES)?;
    match format {
        IconFormat::Png => {
            let mut reader = ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Png);
            let mut limits = Limits::default();
            limits.max_alloc = Some(MAX_DECODE_BYTES);
            reader.limits(limits);
            let decoder = reader.into_decoder().ok()?;
            if decoder.total_bytes() > MAX_DECODE_BYTES {
                return None;
            }
            let (w, h) = decoder.dimensions();
            if w == 0 || h == 0 {
                return None;
            }
            if w <= raster_px && h <= raster_px {
                drop(decoder);
                return Some(ImageBytes::new(bytes));
            }
            let resized = DynamicImage::from_decoder(decoder)
                .ok()?
                .thumbnail(raster_px, raster_px)
                .to_rgba8();
            encode_rgba_png(&resized)
        }
        IconFormat::Svg => rasterize_svg_bytes(&bytes, raster_px),
    }
}

fn rasterize_svg_bytes(bytes: &[u8], target_px: u32) -> Option<ImageBytes> {
    use resvg::{tiny_skia, usvg};

    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default()).ok()?;
    let size = tree.size();
    let max_edge = size.width().max(size.height());
    if !max_edge.is_finite() || max_edge <= 0.0 {
        return None;
    }
    let scale = target_px as f32 / max_edge;
    let width = (size.width() * scale).round().max(1.0) as u32;
    let height = (size.height() * scale).round().max(1.0) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut rgba = Vec::with_capacity(pixmap.pixels().len() * 4);
    for pixel in pixmap.pixels() {
        let px = pixel.demultiply();
        rgba.extend_from_slice(&[px.red(), px.green(), px.blue(), px.alpha()]);
    }
    let mut png_bytes = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut png_bytes, CompressionType::Fast, FilterType::Sub);
    encoder
        .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
        .ok()?;
    Some(ImageBytes::new(png_bytes))
}

fn encode_rgba_png(image: &image::RgbaImage) -> Option<ImageBytes> {
    let mut png_bytes = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut png_bytes, CompressionType::Fast, FilterType::Sub);
    encoder
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(ImageBytes::new(png_bytes))
}

pub(super) fn decode_symbolic_svg(path: &Path) -> Option<SharedString> {
    let bytes = read_bounded(path, MAX_SYMBOLIC_SVG_BYTES)?;
    let raw = std::str::from_utf8(&bytes).ok()?;
    normalize_symbolic_svg(raw).map(SharedString::from)
}

/// Normalizes a `*-symbolic.svg` document so `<vector>` inherits CSS `currentColor` cleanly across
/// KDE Breeze (`ColorScheme-Text`), Papirus, and GNOME/Adwaita monochrome conventions.
pub(crate) fn normalize_symbolic_svg(raw: &str) -> Option<String> {
    let mut out = replace_color_scheme_style(raw);
    for literal in [
        "#2e3436", "#222222", "#474747", "#bebebe", "#363636", "#dfdfdf", "#232629", "#eff0f1",
        "#fcfcfc", "#444444", "#555555", "#f2f2f2",
    ] {
        out = replace_ascii_case_insensitive(&out, literal, "currentColor");
    }
    // Validate via `usvg` so malformed SVGs cleanly fall back to Lucide icons.
    resvg::usvg::Tree::from_str(&out, &resvg::usvg::Options::default()).ok()?;
    Some(out)
}

fn replace_color_scheme_style(raw: &str) -> String {
    let mut result = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(style_start) = find_ascii_case_insensitive(rest, "<style") {
        let Some(tag_end_rel) = rest[style_start..].find('>') else {
            break;
        };
        let content_start = style_start + tag_end_rel + 1;
        let Some(close_rel) = find_ascii_case_insensitive(&rest[content_start..], "</style>")
        else {
            break;
        };
        let close_start = content_start + close_rel;
        let block_end = close_start + "</style>".len();
        let style_body = &rest[content_start..close_start];
        result.push_str(&rest[..style_start]);
        if style_body.contains("ColorScheme-Text") {
            result.push_str(
                "<style id=\"current-color-scheme\">.ColorScheme-Text{color:currentColor;fill:currentColor;}</style>",
            );
        } else {
            result.push_str(&rest[style_start..block_end]);
        }
        rest = &rest[block_end..];
    }
    result.push_str(rest);
    result
}

fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let needle_bytes = needle.as_bytes();
    if needle_bytes.is_empty() || needle_bytes.len() > haystack.len() {
        return None;
    }
    let hay = haystack.as_bytes();
    hay.windows(needle_bytes.len())
        .position(|window| window.eq_ignore_ascii_case(needle_bytes))
}

fn replace_ascii_case_insensitive(input: &str, needle: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = find_ascii_case_insensitive(rest, needle) {
        out.push_str(&rest[..pos]);
        out.push_str(replacement);
        rest = &rest[pos + needle.len()..];
    }
    out.push_str(rest);
    out
}
