//! ICC color profile inspection and ICC -> sRGB color management.

use std::sync::Arc;

use super::Error;

/// Reusable 8-bit straight-RGBA ICC -> sRGB in-place color transform.
pub struct IccTransform {
    executor: Arc<dyn moxcms::InPlaceTransformExecutor<u8> + Send + Sync>,
}

impl IccTransform {
    /// Builds an ICC -> sRGB transform from `icc_bytes`, returning `Ok(None)` when empty.
    ///
    /// # Errors
    /// Returns [`Error::ColorTransform`] if the embedded ICC profile is malformed or incompatible
    /// with 8-bit RGBA layout.
    pub fn new_to_srgb(icc_bytes: &[u8]) -> Result<Option<Self>, Error> {
        if icc_bytes.is_empty() {
            return Ok(None);
        }
        let src_profile = moxcms::ColorProfile::new_from_slice(icc_bytes)
            .map_err(|err| Error::ColorTransform(err.to_string()))?;
        let dst_profile = moxcms::ColorProfile::new_srgb();
        let executor = src_profile
            .create_in_place_transform_8bit(
                moxcms::Layout::Rgba,
                &dst_profile,
                moxcms::TransformOptions::default(),
            )
            .map_err(|err| Error::ColorTransform(err.to_string()))?;
        Ok(Some(Self { executor }))
    }

    /// Transforms an RGBA8 buffer in place to sRGB.
    ///
    /// # Errors
    /// Returns [`Error::ColorTransform`] if the transform fails on the buffer layout.
    pub fn apply(&self, image: &mut image::RgbaImage) -> Result<(), Error> {
        self.executor
            .transform(image.as_mut())
            .map_err(|err| Error::ColorTransform(err.to_string()))
    }
}

/// Extracts a human-readable ICC color profile description if the profile is valid.
pub fn icc_profile_name(icc_bytes: &[u8]) -> Option<String> {
    let profile = moxcms::ColorProfile::new_from_slice(icc_bytes).ok()?;
    profile.description.as_ref().and_then(|desc| match desc {
        moxcms::ProfileText::PlainString(text) => non_empty(text),
        moxcms::ProfileText::Localizable(entries) => {
            entries.iter().find_map(|entry| non_empty(&entry.value))
        }
        moxcms::ProfileText::Description(info) => non_empty(&info.unicode_string)
            .or_else(|| non_empty(&info.ascii_string))
            .or_else(|| non_empty(&info.mac_string)),
    })
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Converts a decoded Straight RGBA8 buffer tagged with `icc_bytes` into standard sRGB.
///
/// Returns `Ok(true)` if a transform was applied, or `Ok(false)` when `icc_bytes` is empty.
///
/// # Errors
/// Returns [`Error::ColorTransform`] if the embedded ICC profile is malformed or incompatible
/// with 8-bit RGBA layout.
pub fn normalize_icc_to_srgb(
    image: &mut image::RgbaImage,
    icc_bytes: &[u8],
) -> Result<bool, Error> {
    let Some(transform) = IccTransform::new_to_srgb(icc_bytes)? else {
        return Ok(false);
    };
    transform.apply(image)?;
    Ok(true)
}
