//! Pure-Rust AVIF inspection and decoding backed by `av1oxide`.

use av1oxide::{
    BitDepth, ChromaFormat,
    avif::{AvifDecodeConfig, decode_with, parse_info_with},
};
use tokio_util::sync::CancellationToken;

use super::{ModernDecoded, downscale_if_needed, unpremultiply_rgba8};
use crate::service::image::{
    Error, color,
    decode::{DecodeLimits, check_cancel, check_dimension_and_byte_limits},
    metadata::{
        self, MAX_INSPECT_ALLOC_BYTES, MAX_INSPECT_EDGE_PX, MetadataBundle, ModernMetadataInput,
    },
    source::Format,
};

fn avif_error(err: impl std::fmt::Display) -> Error {
    Error::Codec {
        format: "AVIF",
        detail: err.to_string(),
    }
}

fn color_type_label(chroma: ChromaFormat, depth: BitDepth, has_alpha: bool) -> String {
    let bits = match depth {
        BitDepth::Eight => 8,
        BitDepth::Ten => 10,
        BitDepth::Twelve => 12,
    };
    let channels = match (chroma == ChromaFormat::Monochrome, has_alpha) {
        (true, false) => "L",
        (true, true) => "La",
        (false, false) => "Rgb",
        (false, true) => "Rgba",
    };
    format!("{channels}{bits}")
}

fn inspect_config() -> AvifDecodeConfig {
    AvifDecodeConfig {
        n_threads: 0,
        max_pixels: u64::from(MAX_INSPECT_EDGE_PX) * u64::from(MAX_INSPECT_EDGE_PX),
        allocation_limit: usize::try_from(MAX_INSPECT_ALLOC_BYTES).ok(),
        apply_grain: true,
        strict: false,
        decode_gain_map: false,
    }
}

pub(super) fn inspect(bytes: &[u8], file_bytes: Option<u64>) -> Result<MetadataBundle, Error> {
    let info = parse_info_with(bytes, &inspect_config()).map_err(avif_error)?;
    Ok(metadata::from_modern_input(ModernMetadataInput {
        format: Format::Avif,
        width: info.width,
        height: info.height,
        file_bytes,
        color_type: color_type_label(info.chroma_format, info.bit_depth, info.has_alpha),
        has_alpha: info.has_alpha,
        raw_icc: info.icc_profile,
        raw_exif: info.exif,
        frame_count: None,
    }))
}

pub(super) fn decode(
    bytes: &[u8],
    preview_edge: Option<u32>,
    limits: DecodeLimits,
    cancel: &CancellationToken,
) -> Result<ModernDecoded, Error> {
    check_cancel(cancel)?;
    let mut metadata = inspect(bytes, Some(bytes.len() as u64))?;
    check_cancel(cancel)?;
    check_dimension_and_byte_limits(metadata.technical.width, metadata.technical.height, limits)?;

    let max_pixels = u64::from(limits.max_edge_px)
        .saturating_mul(u64::from(limits.max_edge_px))
        .min(limits.max_decoded_bytes / 4);
    let config = AvifDecodeConfig {
        n_threads: 0,
        max_pixels,
        allocation_limit: usize::try_from(limits.max_decoded_bytes.saturating_mul(2)).ok(),
        apply_grain: true,
        strict: false,
        decode_gain_map: false,
    };

    let decoded = decode_with(bytes, &config).map_err(avif_error)?;
    check_cancel(cancel)?;

    let width = decoded.width();
    let height = decoded.height();
    check_dimension_and_byte_limits(width, height, limits)?;

    let pixel_bytes = usize::try_from(
        u64::from(width)
            .saturating_mul(u64::from(height))
            .saturating_mul(4),
    )
    .map_err(|_| Error::TooLarge {
        limit_bytes: limits.max_decoded_bytes,
        actual_bytes: u64::MAX,
    })?;
    let mut buf = vec![0u8; pixel_bytes];
    decoded.write_rgba8_into(&mut buf).map_err(avif_error)?;
    if decoded.premultiplied_alpha() {
        unpremultiply_rgba8(&mut buf);
    }

    let rgba = image::RgbaImage::from_raw(width, height, buf)
        .ok_or_else(|| avif_error("decoded AVIF RGBA buffer size mismatch"))?;
    let (mut rgba, is_preview_downscaled) = downscale_if_needed(rgba, preview_edge);
    check_cancel(cancel)?;

    let was_color_managed = match metadata.raw_icc.as_deref() {
        Some(icc) if !icc.is_empty() => match color::normalize_icc_to_srgb(&mut rgba, icc) {
            Ok(applied) => applied,
            Err(err) => {
                tracing::warn!(error = %err, "AVIF ICC profile conversion failed; keeping raw pixels");
                false
            }
        },
        _ => false,
    };

    if !is_preview_downscaled {
        metadata.technical.width = rgba.width();
        metadata.technical.height = rgba.height();
    }

    Ok(ModernDecoded {
        rgba,
        metadata,
        was_color_managed,
        is_preview_downscaled,
    })
}
