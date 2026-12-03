//! Pure-Rust JPEG XL inspection and decoding backed by `jxl-oxide` and `moxcms`.

use std::io::Cursor;

use jxl_oxide::{AllocTracker, AuxBoxData, EnumColourEncoding, JxlImage, Moxcms, RenderingIntent};
use tokio_util::sync::CancellationToken;

use super::{ModernDecoded, downscale_if_needed, unpremultiply_rgba8};
use crate::service::image::{
    Error,
    decode::{DecodeLimits, check_cancel, check_dimension_and_byte_limits},
    metadata::{self, MAX_INSPECT_ALLOC_BYTES, MetadataBundle, ModernMetadataInput},
    source::Format,
};

fn jxl_error(err: impl std::fmt::Display) -> Error {
    Error::Codec {
        format: "JXL",
        detail: err.to_string(),
    }
}

fn color_type_label(image: &JxlImage) -> String {
    let pf = image.pixel_format();
    let bits = image.image_header().metadata.bit_depth.bits_per_sample();
    let channels = match (pf.is_grayscale(), pf.has_alpha()) {
        (true, false) => "L",
        (true, true) => "La",
        (false, false) => "Rgb",
        (false, true) => "Rgba",
    };
    format!("{channels}{bits}")
}

fn extract_jxl_exif(image: &JxlImage) -> Option<Vec<u8>> {
    let AuxBoxData::Data(exif) = image.aux_boxes().first_exif().ok()? else {
        return None;
    };
    let offset = exif.tiff_header_offset() as usize;
    exif.payload()
        .get(offset..)
        .filter(|slice| !slice.is_empty())
        .map(ToOwned::to_owned)
}

fn is_alpha_premultiplied(image: &JxlImage) -> bool {
    image
        .image_header()
        .metadata
        .ec_info
        .iter()
        .any(|ec| ec.alpha_associated() == Some(true))
}

fn metadata_from_jxl(image: &JxlImage, file_bytes: Option<u64>) -> MetadataBundle {
    let pf = image.pixel_format();
    let raw_icc = image
        .original_icc()
        .filter(|icc| !icc.is_empty())
        .map(ToOwned::to_owned);
    let raw_exif = extract_jxl_exif(image);
    let frame_count = if image.image_header().metadata.animation.is_some() {
        let count = image.num_loaded_keyframes();
        u32::try_from(count).ok().filter(|&n| n > 0)
    } else {
        None
    };

    metadata::from_modern_input(ModernMetadataInput {
        format: Format::Jxl,
        width: image.width(),
        height: image.height(),
        file_bytes,
        color_type: color_type_label(image),
        has_alpha: pf.has_alpha(),
        raw_icc,
        raw_exif,
        frame_count,
    })
}

pub(super) fn inspect(bytes: &[u8], file_bytes: Option<u64>) -> Result<MetadataBundle, Error> {
    let limit = usize::try_from(MAX_INSPECT_ALLOC_BYTES).unwrap_or(usize::MAX);
    let image = JxlImage::builder()
        .alloc_tracker(AllocTracker::with_limit(limit))
        .read(Cursor::new(bytes))
        .map_err(jxl_error)?;
    Ok(metadata_from_jxl(&image, file_bytes))
}

pub(super) fn decode(
    bytes: &[u8],
    preview_edge: Option<u32>,
    limits: DecodeLimits,
    cancel: &CancellationToken,
) -> Result<ModernDecoded, Error> {
    check_cancel(cancel)?;
    let alloc_limit =
        usize::try_from(limits.max_decoded_bytes.saturating_mul(2)).unwrap_or(usize::MAX);
    let mut jxl = JxlImage::builder()
        .alloc_tracker(AllocTracker::with_limit(alloc_limit))
        .read(Cursor::new(bytes))
        .map_err(jxl_error)?;
    check_cancel(cancel)?;

    let mut metadata = metadata_from_jxl(&jxl, Some(bytes.len() as u64));
    check_dimension_and_byte_limits(metadata.technical.width, metadata.technical.height, limits)?;

    jxl.set_cms(Moxcms);
    jxl.request_color_encoding(EnumColourEncoding::srgb(RenderingIntent::Relative));
    let was_color_managed = jxl.original_icc().is_some()
        || jxl.pixel_format().has_black()
        || !jxl.rendered_icc().is_empty();

    let render = if jxl.num_loaded_keyframes() > 0 {
        jxl.render_frame(0)
    } else {
        jxl.render_loading_frame()
    }
    .map_err(jxl_error)?;
    check_cancel(cancel)?;

    let mut stream = render.stream();
    let width = stream.width();
    let height = stream.height();
    let channels = stream.channels() as usize;
    check_dimension_and_byte_limits(width, height, limits)?;

    let sample_count = usize::try_from(
        u64::from(width)
            .saturating_mul(u64::from(height))
            .saturating_mul(channels as u64),
    )
    .map_err(|_| Error::TooLarge {
        limit_bytes: limits.max_decoded_bytes,
        actual_bytes: u64::MAX,
    })?;
    let mut samples = vec![0u8; sample_count];
    stream.write_to_buffer(&mut samples);

    let mut rgba_bytes = match channels {
        4 => samples,
        3 => {
            let mut out = Vec::with_capacity((width as usize) * (height as usize) * 4);
            for &[r, g, b] in samples.as_chunks::<3>().0 {
                out.extend_from_slice(&[r, g, b, 255]);
            }
            out
        }
        2 => {
            let mut out = Vec::with_capacity((width as usize) * (height as usize) * 4);
            for &[g, a] in samples.as_chunks::<2>().0 {
                out.extend_from_slice(&[g, g, g, a]);
            }
            out
        }
        1 => {
            let mut out = Vec::with_capacity((width as usize) * (height as usize) * 4);
            for &g in &samples {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        other => {
            return Err(jxl_error(format!(
                "unsupported JXL output channel count: {other}"
            )));
        }
    };

    if is_alpha_premultiplied(&jxl) {
        unpremultiply_rgba8(&mut rgba_bytes);
    }

    let rgba = image::RgbaImage::from_raw(width, height, rgba_bytes)
        .ok_or_else(|| jxl_error("decoded JXL RGBA buffer size mismatch"))?;
    let (rgba, is_preview_downscaled) = downscale_if_needed(rgba, preview_edge);
    check_cancel(cancel)?;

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
