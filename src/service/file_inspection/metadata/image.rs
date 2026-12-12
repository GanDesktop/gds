//! Bounded raster image header probing (PNG IHDR/tRNS and `image` decoder headers).

use std::io::Cursor;

use ::image::{ExtendedColorType, ImageDecoder, ImageFormat, ImageReader, Limits};

use super::{ImageFacts, PixelSize};

pub(super) fn image_facts(format: ImageFormat, bytes: &[u8]) -> Option<ImageFacts> {
    if !matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::Gif
            | ImageFormat::WebP
            | ImageFormat::Bmp
            | ImageFormat::Tiff
            | ImageFormat::Ico
            | ImageFormat::Pnm
            | ImageFormat::Tga
            | ImageFormat::Dds
            | ImageFormat::OpenExr
            | ImageFormat::Hdr
            | ImageFormat::Farbfeld
            | ImageFormat::Avif
            | ImageFormat::Qoi
    ) {
        return None;
    }
    let mut facts = ImageFacts {
        size: None,
        bit_depth: None,
        alpha: None,
    };
    if format == ImageFormat::Png {
        probe_png(&mut facts, bytes);
        return Some(facts);
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    if let Ok(decoder) = reader.into_decoder() {
        let (width, height) = decoder.dimensions();
        facts.size = PixelSize::new(width, height);
        let color = decoder.original_color_type();
        facts.bit_depth = bits_per_channel(color);
        if format == ImageFormat::WebP {
            facts.alpha = Some(has_alpha(color));
        }
    }
    Some(facts)
}

/// PNG states bit depth, colour type and palette transparency in IHDR/tRNS.
fn probe_png(facts: &mut ImageFacts, bytes: &[u8]) {
    let decoder = png_header_decoder(bytes);
    match decoder.read_info() {
        Ok(reader) => {
            let info = reader.info();
            apply_png_info(facts, info, Some(info.trns.is_some()));
        }
        Err(_) => {
            // Prefixes truncated before IDAT fail read_info(); fall back to IHDR so
            // dimensions, bit depth and non-indexed alpha still appear when valid.
            let mut header = png_header_decoder(bytes);
            if let Ok(info) = header.read_header_info() {
                apply_png_info(facts, info, None);
            }
        }
    }
}

fn png_header_decoder(bytes: &[u8]) -> png::Decoder<Cursor<&[u8]>> {
    let mut decoder =
        png::Decoder::new_with_limits(Cursor::new(bytes), png::Limits { bytes: 1024 * 1024 });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder
}

fn apply_png_info(facts: &mut ImageFacts, info: &png::Info<'_>, trns: Option<bool>) {
    facts.size = PixelSize::new(info.width, info.height);
    facts.bit_depth = Some(match info.bit_depth {
        png::BitDepth::One => 1,
        png::BitDepth::Two => 2,
        png::BitDepth::Four => 4,
        png::BitDepth::Eight => 8,
        png::BitDepth::Sixteen => 16,
    });
    facts.alpha = match info.color_type {
        png::ColorType::GrayscaleAlpha | png::ColorType::Rgba => Some(true),
        png::ColorType::Grayscale | png::ColorType::Rgb => Some(false),
        png::ColorType::Indexed => trns,
    };
}

fn bits_per_channel(color: ExtendedColorType) -> Option<u8> {
    let channels = color.channel_count() as u16;
    let bits = color.bits_per_pixel();
    (channels > 0 && bits.is_multiple_of(channels)).then_some((bits / channels) as u8)
}

fn has_alpha(color: ExtendedColorType) -> bool {
    matches!(
        color,
        ExtendedColorType::A8
            | ExtendedColorType::La1
            | ExtendedColorType::La2
            | ExtendedColorType::La4
            | ExtendedColorType::La8
            | ExtendedColorType::La16
            | ExtendedColorType::Rgba1
            | ExtendedColorType::Rgba2
            | ExtendedColorType::Rgba4
            | ExtendedColorType::Rgba8
            | ExtendedColorType::Rgba16
            | ExtendedColorType::Rgba32F
            | ExtendedColorType::Bgra8
    )
}
