//! Pure-Rust AVIF inspection and decoding backed by `av1oxide`.

use av1oxide::{
    BitDepth, ChromaFormat,
    avif::{AvifDecodeConfig, decode_with, parse_info_with},
};
use tokio_util::sync::CancellationToken;

use super::{ModernDecoded, channel_color_type_label, codec_error, finalize_modern};
use crate::service::{
    image::{
        Error,
        decode::{DecodeLimits, check_cancel, check_dimension_and_byte_limits},
        metadata::{
            self, MAX_INSPECT_ALLOC_BYTES, MAX_INSPECT_EDGE_PX, MetadataBundle, ModernMetadataInput,
        },
        source::Format,
    },
    svg::demultiply_rgba_in_place,
};

fn avif_error(err: impl std::fmt::Display) -> Error {
    codec_error("AVIF", err)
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
    let bits = match info.bit_depth {
        BitDepth::Eight => 8,
        BitDepth::Ten => 10,
        BitDepth::Twelve => 12,
    };
    Ok(metadata::from_modern_input(ModernMetadataInput {
        format: Format::Avif,
        width: info.width,
        height: info.height,
        file_bytes,
        color_type: channel_color_type_label(
            info.chroma_format == ChromaFormat::Monochrome,
            info.has_alpha,
            bits,
        ),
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
    let metadata = inspect(bytes, Some(bytes.len() as u64))?;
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
        demultiply_rgba_in_place(&mut buf);
    }

    let rgba = image::RgbaImage::from_raw(width, height, buf)
        .ok_or_else(|| avif_error("decoded AVIF RGBA buffer size mismatch"))?;
    finalize_modern("AVIF", rgba, metadata, preview_edge, false, cancel)
}
