//! Pure-Rust HEIF/HEIC inspection and decoding backed by `heic-decoder`.

use tokio_util::sync::CancellationToken;

use super::{ModernDecoded, downscale_if_needed, unpremultiply_rgba8};
use crate::service::image::{
    Error, color,
    decode::{DecodeLimits, check_cancel, check_dimension_and_byte_limits},
    metadata::{self, MetadataBundle, ModernMetadataInput},
    source::Format,
};

fn heif_error(err: impl std::fmt::Display) -> Error {
    Error::Codec {
        format: "HEIF",
        detail: err.to_string(),
    }
}

fn color_type_label(chroma_format_idc: u32, bit_depth: u32, has_alpha: bool) -> String {
    let channels = match (chroma_format_idc == 0, has_alpha) {
        (true, false) => "L",
        (true, true) => "La",
        (false, false) => "Rgb",
        (false, true) => "Rgba",
    };
    format!("{channels}{bit_depth}")
}

pub(super) fn inspect(bytes: &[u8], file_bytes: Option<u64>) -> Result<MetadataBundle, Error> {
    let info = heic_decoder::probe(bytes).map_err(heif_error)?;
    let width =
        u32::try_from(info.width).map_err(|_| heif_error("HEIF width exceeds 32-bit bounds"))?;
    let height =
        u32::try_from(info.height).map_err(|_| heif_error("HEIF height exceeds 32-bit bounds"))?;
    let meta = heic_decoder::read_metadata(bytes).unwrap_or_default();
    let has_alpha = info.alpha_bit_depth.is_some();

    Ok(metadata::from_modern_input(ModernMetadataInput {
        format: Format::Heif,
        width,
        height,
        file_bytes,
        color_type: color_type_label(info.chroma_format_idc, info.bit_depth_luma, has_alpha),
        has_alpha,
        raw_icc: meta.icc_profile,
        raw_exif: meta.exif,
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

    let decoded = heic_decoder::decode_with(
        bytes,
        &heic_decoder::DecodeOptions {
            apply_transforms: true,
        },
    )
    .map_err(heif_error)?;
    check_cancel(cancel)?;

    let mut converted = decoded.to_rgba8().map_err(heif_error)?;
    let width = u32::try_from(converted.width)
        .map_err(|_| heif_error("HEIF decoded width exceeds 32-bit bounds"))?;
    let height = u32::try_from(converted.height)
        .map_err(|_| heif_error("HEIF decoded height exceeds 32-bit bounds"))?;
    check_dimension_and_byte_limits(width, height, limits)?;

    if converted.premultiplied {
        unpremultiply_rgba8(&mut converted.data);
    }

    let rgba = image::RgbaImage::from_raw(width, height, converted.data)
        .ok_or_else(|| heif_error("decoded HEIF RGBA buffer size mismatch"))?;
    let (mut rgba, is_preview_downscaled) = downscale_if_needed(rgba, preview_edge);
    check_cancel(cancel)?;

    let was_color_managed = match metadata.raw_icc.as_deref() {
        Some(icc) if !icc.is_empty() => match color::normalize_icc_to_srgb(&mut rgba, icc) {
            Ok(applied) => applied,
            Err(err) => {
                tracing::warn!(error = %err, "HEIF ICC profile conversion failed; keeping raw pixels");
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
