//! Bounded multi-frame decoding for animated GIF, Animated WebP, and APNG images.

#[cfg(test)]
mod tests;

use std::{io::Cursor, num::NonZeroU32, sync::Arc, time::Duration};

use image::{
    AnimationDecoder as _, Delay, DynamicImage, ImageDecoder as _, Limits,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
    metadata::{LoopCount, Orientation},
};
use tokio_util::sync::CancellationToken;

use super::{Error, color, decode::check_cancel, metadata::MetadataBundle, source::Format};

const DEFAULT_FALLBACK_DELAY: Duration = Duration::from_millis(100);
const MIN_MODERN_FRAME_DELAY: Duration = Duration::from_millis(10);
const GIF_FAST_DELAY_THRESHOLD_MS: u64 = 20;
const MAX_FRAME_DELAY: Duration = Duration::from_secs(60);
/// Floor for single-frame decoder scratch allocations (palette / LZW buffers) when tests or
/// callers specify very small total animation byte budgets.
const MIN_DECODER_SCRATCH_BYTES: u64 = 64 * 1024;

/// Next playback position produced by [`Animation::next_step`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimationStep {
    pub frame_index: usize,
    pub completed_loops: u32,
}

/// Loop policy reported by an animated image container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationRepeat {
    Infinite,
    Finite(NonZeroU32),
}

impl From<LoopCount> for AnimationRepeat {
    fn from(value: LoopCount) -> Self {
        match value {
            LoopCount::Infinite => Self::Infinite,
            LoopCount::Finite(n) => Self::Finite(n),
        }
    }
}

/// One composited Straight-RGBA8 animation frame paired with its normalized display duration.
#[derive(Clone, Debug)]
pub struct AnimationFrame {
    pub rgba: Arc<image::RgbaImage>,
    pub delay: Duration,
}

/// Decoded multi-frame animation sequence ready for playback.
#[derive(Clone, Debug)]
pub struct Animation {
    pub frames: Vec<AnimationFrame>,
    pub repeat: AnimationRepeat,
    pub total_duration: Duration,
    /// `true` when decoding stopped early after reaching [`AnimationLimits`].
    pub truncated: bool,
}

impl Animation {
    /// Number of decoded frames (always `>= 2`).
    #[must_use]
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// Returns the frame at `index`, if in bounds.
    #[must_use]
    pub fn frame(&self, index: usize) -> Option<&AnimationFrame> {
        self.frames.get(index)
    }

    /// Computes the next playback position after displaying `current`.
    ///
    /// Returns `None` when a finite repeat budget has completed on the final frame.
    #[must_use]
    pub fn next_step(&self, current: usize, completed_loops: u32) -> Option<AnimationStep> {
        if self.frames.is_empty() {
            return None;
        }
        if current + 1 < self.frames.len() {
            return Some(AnimationStep {
                frame_index: current + 1,
                completed_loops,
            });
        }
        match self.repeat {
            AnimationRepeat::Infinite => Some(AnimationStep {
                frame_index: 0,
                completed_loops: completed_loops.saturating_add(1),
            }),
            AnimationRepeat::Finite(max_loops) => {
                let next_loops = completed_loops.saturating_add(1);
                (next_loops < max_loops.get()).then_some(AnimationStep {
                    frame_index: 0,
                    completed_loops: next_loops,
                })
            }
        }
    }
}

/// Resource bounds enforced while decoding multi-frame animations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimationLimits {
    pub max_frames: usize,
    pub max_edge_px: u32,
    pub max_total_decoded_bytes: u64,
}

impl Default for AnimationLimits {
    fn default() -> Self {
        Self {
            max_frames: 600,
            max_edge_px: 32_768,
            max_total_decoded_bytes: 256 * 1024 * 1024,
        }
    }
}

/// Normalizes a container frame delay to viewer playback timing.
///
/// Follows standard web/viewer semantics:
/// - GIF delays `< 20 ms` (0 or 10 ms) normalize to `100 ms`.
/// - Animated WebP and APNG zero delays normalize to `100 ms`, while non-zero delays clamp to at
///   least `10 ms` (100 FPS ceiling).
#[must_use]
pub fn normalize_frame_delay(delay: Delay, format: Format) -> Duration {
    let (numer, denom) = delay.numer_denom_ms();
    let ms = if denom == 0 {
        0
    } else {
        (u64::from(numer) + u64::from(denom) / 2) / u64::from(denom)
    };
    let duration = match format {
        Format::Gif if ms < GIF_FAST_DELAY_THRESHOLD_MS => DEFAULT_FALLBACK_DELAY,
        Format::Gif => Duration::from_millis(ms),
        _ if ms == 0 => DEFAULT_FALLBACK_DELAY,
        _ => Duration::from_millis(ms).max(MIN_MODERN_FRAME_DELAY),
    };
    duration.min(MAX_FRAME_DELAY)
}

/// Decodes all frames of an animated GIF, Animated WebP, or APNG payload under bounded limits.
///
/// Returns `Ok(None)` when the payload is static (single frame), not an animatable format, uses an
/// unsupported APNG depth (such as 16-bit APNG), or cannot fit at least 2 frames within
/// [`AnimationLimits::max_total_decoded_bytes`].
///
/// # Errors
/// Returns [`Error::Cancelled`] or [`Error::Decode`] for malformed animated streams.
pub fn decode_animation_bytes(
    bytes: &[u8],
    format: Format,
    metadata: &MetadataBundle,
    limits: AnimationLimits,
    cancel: &CancellationToken,
) -> Result<Option<Animation>, Error> {
    check_cancel(cancel)?;
    if !format.capabilities().can_play_animation {
        return Ok(None);
    }
    if metadata.technical.frame_count.is_some_and(|n| n <= 1) {
        return Ok(None);
    }
    let min_two_frame_bytes = u64::from(metadata.technical.width)
        .saturating_mul(u64::from(metadata.technical.height))
        .saturating_mul(8);
    if min_two_frame_bytes > limits.max_total_decoded_bytes {
        return Ok(None);
    }

    let mut img_limits = Limits::no_limits();
    img_limits.max_image_width = Some(limits.max_edge_px);
    img_limits.max_image_height = Some(limits.max_edge_px);
    img_limits.max_alloc = Some(
        limits
            .max_total_decoded_bytes
            .max(MIN_DECODER_SCRATCH_BYTES),
    );

    let (repeat, frames_iter) = match format {
        Format::Gif => {
            let mut decoder = GifDecoder::new(Cursor::new(bytes))?;
            decoder.set_limits(img_limits)?;
            let repeat = AnimationRepeat::from(decoder.loop_count());
            (repeat, decoder.into_frames())
        }
        Format::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
            if !decoder.has_animation() {
                return Ok(None);
            }
            decoder.set_limits(img_limits)?;
            let repeat = AnimationRepeat::from(decoder.loop_count());
            (repeat, decoder.into_frames())
        }
        Format::Png => {
            let decoder = PngDecoder::with_limits(Cursor::new(bytes), img_limits)?;
            if !decoder.is_apng()? {
                return Ok(None);
            }
            match decoder.apng() {
                Ok(apng) => {
                    let repeat = AnimationRepeat::from(apng.loop_count());
                    (repeat, apng.into_frames())
                }
                Err(image::ImageError::Unsupported(_)) => return Ok(None),
                Err(err) => return Err(err.into()),
            }
        }
        _ => return Ok(None),
    };

    let orientation = Orientation::from_exif(metadata.technical.orientation)
        .filter(|&o| o != Orientation::NoTransforms);
    let icc_transform = metadata.raw_icc.as_deref().and_then(|icc| {
        match color::IccTransform::new_to_srgb(icc) {
            Ok(transform) => transform,
            Err(err) => {
                tracing::warn!(error = %err, "animation ICC profile conversion failed; keeping raw pixels");
                None
            }
        }
    });

    let mut frames = Vec::new();
    let mut total_bytes = 0u64;
    let mut total_duration = Duration::ZERO;
    let mut truncated = false;

    for frame_result in frames_iter {
        check_cancel(cancel)?;
        if frames.len() >= limits.max_frames {
            truncated = true;
            break;
        }
        let frame = frame_result?;
        let delay = normalize_frame_delay(frame.delay(), format);
        let mut rgba = frame.into_buffer();

        if let Some(orient) = orientation {
            let mut dynamic = DynamicImage::ImageRgba8(rgba);
            dynamic.apply_orientation(orient);
            rgba = dynamic.into_rgba8();
        }
        if let Some(transform) = &icc_transform
            && let Err(err) = transform.apply(&mut rgba)
        {
            tracing::warn!(error = %err, "animation frame ICC conversion failed; keeping raw pixels");
        }

        let frame_bytes = u64::from(rgba.width())
            .saturating_mul(u64::from(rgba.height()))
            .saturating_mul(4);
        if total_bytes.saturating_add(frame_bytes) > limits.max_total_decoded_bytes {
            if frames.len() >= 2 {
                truncated = true;
                break;
            }
            return Ok(None);
        }

        total_bytes = total_bytes.saturating_add(frame_bytes);
        total_duration = total_duration.saturating_add(delay);
        frames.push(AnimationFrame {
            rgba: Arc::new(rgba),
            delay,
        });
    }

    if frames.len() < 2 {
        return Ok(None);
    }

    Ok(Some(Animation {
        frames,
        repeat,
        total_duration,
        truncated,
    }))
}
