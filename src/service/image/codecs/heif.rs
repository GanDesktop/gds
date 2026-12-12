//! Pure-Rust HEIF/HEIC inspection and decoding backed by `heic-decoder`.

use tokio_util::sync::CancellationToken;

use super::{ModernDecoded, channel_color_type_label, codec_error, finalize_modern};
use crate::service::{
    image::{
        Error,
        decode::{DecodeLimits, check_cancel, check_dimension_and_byte_limits},
        metadata::{self, MetadataBundle, ModernMetadataInput},
        source::Format,
    },
    svg::demultiply_rgba_in_place,
};

fn heif_error(err: impl std::fmt::Display) -> Error {
    codec_error("HEIF", err)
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
        color_type: channel_color_type_label(
            info.chroma_format_idc == 0,
            has_alpha,
            info.bit_depth_luma,
        ),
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
    let metadata = inspect(bytes, Some(bytes.len() as u64))?;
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
        demultiply_rgba_in_place(&mut converted.data);
    }

    let rgba = image::RgbaImage::from_raw(width, height, converted.data)
        .ok_or_else(|| heif_error("decoded HEIF RGBA buffer size mismatch"))?;
    finalize_modern("HEIF", rgba, metadata, preview_edge, false, cancel)
}
