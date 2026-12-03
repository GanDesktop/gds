use std::{
    io::{self, Cursor},
    path::Path,
};

use crate::persistence::regular_file::{self, SymlinkPolicy};

use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage, metadata::Orientation,
};

use super::{EDGE, Error};

const MAX_DECODE_BYTES: u64 = 128 * 1024 * 1024;

/// A generated thumbnail image paired with optional original source pixel dimensions
/// for FreeDesktop `Thumb::Image::Width` / `Thumb::Image::Height` cache metadata.
pub(in crate::service::file_inspection) struct Generated {
    pub(super) image: RgbaImage,
    pub(super) source_dimensions: Option<(u32, u32)>,
}

impl Generated {
    pub(super) fn image_only(image: RgbaImage) -> Self {
        Self {
            image,
            source_dimensions: None,
        }
    }
}

/// # Errors
/// Reports unreadable, unsupported or oversized images.
pub(super) fn load(path: &Path, max_source_bytes: u64) -> Result<Generated, Error> {
    let max_source_bytes = max_source_bytes.max(1);
    let read = regular_file::read_bounded(path, max_source_bytes, SymlinkPolicy::Follow).map_err(
        |error| match error.kind() {
            io::ErrorKind::InvalidData => Error::TooLarge,
            io::ErrorKind::InvalidInput | io::ErrorKind::IsADirectory => Error::NotFile,
            _ => Error::Io(error),
        },
    )?;
    load_bytes(&read.contents, Some(path), max_source_bytes)
}

/// # Errors
/// Reports unsupported, malformed or oversized embedded images.
pub(super) fn load_bytes(
    bytes: &[u8],
    path: Option<&Path>,
    max_source_bytes: u64,
) -> Result<Generated, Error> {
    let max_source_bytes = max_source_bytes.max(1);
    if bytes.len() as u64 > max_source_bytes {
        return Err(Error::TooLarge);
    }
    if is_svg_source(bytes, path) {
        return render_svg(bytes);
    }
    #[cfg(feature = "image-engine")]
    if let Some(result) = crate::service::image::decode::decode_modern_thumbnail_bytes(
        bytes,
        path,
        EDGE,
        MAX_DECODE_BYTES,
    ) {
        return result
            .map(|thumb| Generated {
                image: thumb.image,
                source_dimensions: thumb.source_dimensions,
            })
            .map_err(|err| match err {
                crate::service::image::Error::TooLarge { .. }
                | crate::service::image::Error::DimensionsTooLarge { .. } => Error::TooLarge,
                other => Error::Image(::image::ImageError::Decoding(
                    ::image::error::DecodingError::new(
                        ::image::error::ImageFormatHint::Unknown,
                        other,
                    ),
                )),
            });
    }
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    if reader.format().is_none()
        && let Some(path) = path
    {
        reader.set_format(ImageFormat::from_path(path)?);
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    // Decode in the source pixel format; RGBA conversion happens after resizing.
    if decoder.total_bytes() > MAX_DECODE_BYTES {
        return Err(Error::TooLarge);
    }
    let (raw_w, raw_h) = decoder.dimensions();
    let orientation = decoder.orientation()?;
    let source_dimensions = if matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    ) {
        (raw_h, raw_w)
    } else {
        (raw_w, raw_h)
    };
    let mut image = DynamicImage::from_decoder(decoder)?.thumbnail(EDGE, EDGE);
    image.apply_orientation(orientation);
    Ok(Generated {
        image: image.to_rgba8(),
        source_dimensions: (source_dimensions.0 > 0 && source_dimensions.1 > 0)
            .then_some(source_dimensions),
    })
}

/// Strictly decode an external thumbnailer's PNG output under bounded memory limits, scaling
/// down only when it exceeds `EDGE`.
///
/// # Errors
/// Reports malformed or oversized PNG outputs.
pub(super) fn load_png_bounded(bytes: &[u8]) -> Result<RgbaImage, Error> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let decoder = reader.into_decoder()?;
    if decoder.total_bytes() > MAX_DECODE_BYTES {
        return Err(Error::TooLarge);
    }
    let image = DynamicImage::from_decoder(decoder)?;
    let image = if image.width() > EDGE || image.height() > EDGE {
        image.thumbnail(EDGE, EDGE)
    } else {
        image
    };
    Ok(image.to_rgba8())
}

/// # Errors
/// Reports malformed SVGs/SVGZs or an unavailable raster allocation.
fn render_svg(bytes: &[u8]) -> Result<Generated, Error> {
    let fontdb = crate::service::fonts::SystemFonts::with_current(|fonts| fonts.svg().database());
    let tree = crate::service::svg::parse_tree(bytes, Some(fontdb)).map_err(map_svg_error)?;
    let (image, source_dimensions) =
        crate::service::svg::render_tree_bounded(&tree, EDGE).map_err(map_svg_error)?;
    Ok(Generated {
        image,
        source_dimensions,
    })
}

fn map_svg_error(err: crate::service::svg::SvgError) -> Error {
    match err {
        crate::service::svg::SvgError::TooLarge { .. }
        | crate::service::svg::SvgError::AllocationFailed { .. } => Error::TooLarge,
        crate::service::svg::SvgError::Usvg(err) => Error::Svg(err),
    }
}

fn is_svg_source(bytes: &[u8], path: Option<&Path>) -> bool {
    crate::service::svg::is_svg_or_svgz_bytes(bytes)
        || (crate::service::svg::is_gzip_magic(bytes)
            && path.is_some_and(|p| {
                p.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("svgz"))
            }))
}
