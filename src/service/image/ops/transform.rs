//! Lossless orthogonal rotation, flipping, cropping, and resizing transforms.

use std::borrow::Cow;

use image::{
    RgbaImage,
    imageops::{self, FilterType},
};

use super::super::{Error, PixelRect};

/// Maximum allowed width or height in pixels for an explicit image resize.
pub const MAX_RESIZE_EDGE_PX: u32 = 32_768;

/// Maximum allowed decoded RGBA8 footprint in bytes (1 GiB) for an explicit image resize.
pub const MAX_RESIZE_RGBA_BYTES: u64 = 1024 * 1024 * 1024;

/// Validates target dimensions for an explicit resize against edge and RGBA8 byte limits.
///
/// # Errors
/// Returns [`Error::UnsupportedOperation`] when either dimension is `0`,
/// [`Error::DimensionsTooLarge`] when either edge exceeds [`MAX_RESIZE_EDGE_PX`], or
/// [`Error::TooLarge`] when the RGBA8 byte footprint exceeds [`MAX_RESIZE_RGBA_BYTES`].
pub fn validate_resize_dimensions(width: u32, height: u32) -> Result<(), Error> {
    if width == 0 || height == 0 {
        return Err(Error::UnsupportedOperation(
            "resize dimensions must be greater than zero",
        ));
    }
    if width > MAX_RESIZE_EDGE_PX || height > MAX_RESIZE_EDGE_PX {
        return Err(Error::DimensionsTooLarge {
            width,
            height,
            max_edge: MAX_RESIZE_EDGE_PX,
        });
    }
    let decoded_bytes = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(4);
    if decoded_bytes > MAX_RESIZE_RGBA_BYTES {
        return Err(Error::TooLarge {
            limit_bytes: MAX_RESIZE_RGBA_BYTES,
            actual_bytes: decoded_bytes,
        });
    }
    Ok(())
}

/// Orthogonal rotation steps guaranteed lossless in pixel grid coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OrthogonalRotation {
    #[default]
    Deg0,
    Deg90,
    Deg180,
    Deg270,
}

impl OrthogonalRotation {
    pub const fn rotate_cw(self) -> Self {
        match self {
            Self::Deg0 => Self::Deg90,
            Self::Deg90 => Self::Deg180,
            Self::Deg180 => Self::Deg270,
            Self::Deg270 => Self::Deg0,
        }
    }

    pub const fn rotate_ccw(self) -> Self {
        match self {
            Self::Deg0 => Self::Deg270,
            Self::Deg90 => Self::Deg0,
            Self::Deg180 => Self::Deg90,
            Self::Deg270 => Self::Deg180,
        }
    }

    pub const fn swaps_axes(self) -> bool {
        matches!(self, Self::Deg90 | Self::Deg270)
    }

    pub const fn degrees(self) -> u16 {
        match self {
            Self::Deg0 => 0,
            Self::Deg90 => 90,
            Self::Deg180 => 180,
            Self::Deg270 => 270,
        }
    }
}

/// Non-destructive spatial transformation pipeline evaluated before annotation composition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransformSpec {
    pub rotation: OrthogonalRotation,
    pub flip_h: bool,
    pub flip_v: bool,
    pub crop: Option<PixelRect>,
    pub resize: Option<(u32, u32)>,
}

/// Applies document crop, orthogonal rotation/flip, and optional resize in exact order.
///
/// # Errors
/// Returns [`Error::UnsupportedOperation`] if a crop yields zero area or resize specifies `0`,
/// [`Error::DimensionsTooLarge`] if resize exceeds [`MAX_RESIZE_EDGE_PX`], or [`Error::TooLarge`]
/// if the resized RGBA8 footprint exceeds [`MAX_RESIZE_RGBA_BYTES`].
pub fn apply_transform(source: &RgbaImage, spec: &TransformSpec) -> Result<RgbaImage, Error> {
    let mut current: Cow<'_, RgbaImage> = if let Some(crop) = spec.crop {
        let clamped = crop
            .clamp_to(source.width(), source.height())
            .ok_or(Error::UnsupportedOperation("crop region is empty"))?;
        Cow::Owned(
            imageops::crop_imm(source, clamped.x, clamped.y, clamped.width, clamped.height)
                .to_image(),
        )
    } else {
        Cow::Borrowed(source)
    };

    current = match spec.rotation {
        OrthogonalRotation::Deg0 => current,
        OrthogonalRotation::Deg90 => Cow::Owned(imageops::rotate90(current.as_ref())),
        OrthogonalRotation::Deg180 => match current {
            Cow::Owned(mut owned) => {
                imageops::rotate180_in_place(&mut owned);
                Cow::Owned(owned)
            }
            Cow::Borrowed(borrowed) => Cow::Owned(imageops::rotate180(borrowed)),
        },
        OrthogonalRotation::Deg270 => Cow::Owned(imageops::rotate270(current.as_ref())),
    };

    if spec.flip_h {
        match &mut current {
            Cow::Owned(owned) => imageops::flip_horizontal_in_place(owned),
            Cow::Borrowed(borrowed) => current = Cow::Owned(imageops::flip_horizontal(*borrowed)),
        }
    }
    if spec.flip_v {
        match &mut current {
            Cow::Owned(owned) => imageops::flip_vertical_in_place(owned),
            Cow::Borrowed(borrowed) => current = Cow::Owned(imageops::flip_vertical(*borrowed)),
        }
    }

    if let Some((target_w, target_h)) = spec.resize {
        validate_resize_dimensions(target_w, target_h)?;
        if (target_w, target_h) != current.dimensions() {
            current = Cow::Owned(imageops::resize(
                current.as_ref(),
                target_w,
                target_h,
                FilterType::Lanczos3,
            ));
        }
    }

    Ok(current.into_owned())
}
