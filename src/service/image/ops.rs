//! Offline CPU image transformations, halo-padded redaction operators, and vector/text compositing.

mod redact;
mod shapes;
mod svg;
#[cfg(test)]
mod tests;
mod transform;
mod vector;

use image::RgbaImage;

use super::{Error, PixelRect};

pub use redact::{apply_gaussian_blur, apply_gaussian_blur_from, apply_mosaic, apply_solid_fill};
pub use transform::{
    MAX_RESIZE_EDGE_PX, MAX_RESIZE_RGBA_BYTES, OrthogonalRotation, TransformSpec, apply_transform,
    validate_resize_dimensions,
};
pub use vector::{measure_text_bounds, measure_text_bounds_in_family};

use redact::apply_mosaic_clipped;
use svg::{apply_multiply_polyline, apply_spotlights, flush_vector_overlay};
use vector::{clamp_f32_bounds, clip_target, intersect_rect, op_dirty_bounds, union_rect};

/// Dash pattern applied to vector strokes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StrokeStyle {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

/// Blending mode for freehand [`RasterOp::Polyline`] strokes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
}

/// Cutout geometry for [`RasterOp::Spotlight`] dim masks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpotlightShape {
    #[default]
    Rect,
    Ellipse,
}

/// Canvas-space raster/vector drawing operation consumed by offline composition.
#[derive(Clone, Debug, PartialEq)]
pub enum RasterOp {
    Mosaic {
        region: PixelRect,
        block_size: u32,
    },
    GaussianBlur {
        region: PixelRect,
        radius: u32,
    },
    SolidFill {
        region: PixelRect,
        color: [u8; 4],
    },
    Spotlight {
        shape: SpotlightShape,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        corner_radius: f32,
        dim_color: [u8; 4],
    },
    Line {
        start: [f32; 2],
        end: [f32; 2],
        color: [u8; 4],
        stroke_width: f32,
        stroke_style: StrokeStyle,
    },
    Arrow {
        start: [f32; 2],
        end: [f32; 2],
        color: [u8; 4],
        stroke_width: f32,
        stroke_style: StrokeStyle,
    },
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        color: [u8; 4],
        stroke_width: f32,
        stroke_style: StrokeStyle,
        corner_radius: f32,
        fill: Option<[u8; 4]>,
    },
    Ellipse {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        color: [u8; 4],
        stroke_width: f32,
        stroke_style: StrokeStyle,
        fill: Option<[u8; 4]>,
    },
    Polyline {
        points: Vec<[f32; 2]>,
        color: [u8; 4],
        stroke_width: f32,
        opacity: f32,
        blend_mode: BlendMode,
    },
    StepBadge {
        center: [f32; 2],
        number: u32,
        radius: f32,
        fill: [u8; 4],
        text_color: [u8; 4],
    },
    Text {
        family: String,
        position: [f32; 2],
        content: String,
        font_size: f32,
        color: [u8; 4],
        background: Option<[u8; 4]>,
        outline: Option<([u8; 4], f32)>,
    },
}

/// Composites ordered redactions, vector shapes, and typography onto a canvas image.
///
/// # Errors
/// Returns [`Error::Svg`] or [`Error::TooLarge`] if vector overlay rasterization fails.
pub fn composite_ops(canvas: &mut RgbaImage, ops: &[RasterOp]) -> Result<(), Error> {
    composite_ops_clipped(canvas, ops, None)
}

/// Composites ordered redactions, vector shapes, and typography onto a canvas image,
/// optionally restricting writes to `clip`.
///
/// # Errors
/// Returns [`Error::Svg`] or [`Error::TooLarge`] if vector overlay rasterization fails.
pub fn composite_ops_clipped(
    canvas: &mut RgbaImage,
    ops: &[RasterOp],
    clip: Option<PixelRect>,
) -> Result<(), Error> {
    crate::service::fonts::SystemFonts::with_current(|_| composite_clipped(canvas, ops, clip))
}

fn composite_clipped(
    canvas: &mut RgbaImage,
    ops: &[RasterOp],
    clip: Option<PixelRect>,
) -> Result<(), Error> {
    if ops.is_empty() {
        return Ok(());
    }
    let width = canvas.width();
    let height = canvas.height();
    if width == 0 || height == 0 {
        return Ok(());
    }
    let clip_rect = if let Some(raw) = clip {
        let Some(clamped) = raw.clamp_to(width, height) else {
            return Ok(());
        };
        Some(clamped)
    } else {
        None
    };

    let mut pending_ops: Vec<&RasterOp> = Vec::new();
    let mut dirty_bounds: Option<PixelRect> = None;
    let mut idx = 0;
    while idx < ops.len() {
        let op = &ops[idx];
        match op {
            RasterOp::Mosaic { region, block_size } => {
                flush_vector_overlay(canvas, &mut pending_ops, &mut dirty_bounds, clip_rect)?;
                apply_mosaic_clipped(canvas, *region, *block_size, clip_rect);
                idx += 1;
            }
            RasterOp::GaussianBlur { region, radius } => {
                flush_vector_overlay(canvas, &mut pending_ops, &mut dirty_bounds, clip_rect)?;
                if let Some(target) = clip_target(*region, clip_rect) {
                    apply_gaussian_blur(canvas, target, *radius);
                }
                idx += 1;
            }
            RasterOp::SolidFill { region, color } => {
                flush_vector_overlay(canvas, &mut pending_ops, &mut dirty_bounds, clip_rect)?;
                if let Some(target) = clip_target(*region, clip_rect) {
                    apply_solid_fill(canvas, target, *color);
                }
                idx += 1;
            }
            RasterOp::Spotlight { .. } => {
                flush_vector_overlay(canvas, &mut pending_ops, &mut dirty_bounds, clip_rect)?;
                let start = idx;
                while idx < ops.len() && matches!(ops[idx], RasterOp::Spotlight { .. }) {
                    idx += 1;
                }
                apply_spotlights(canvas, &ops[start..idx], clip_rect)?;
            }
            RasterOp::Polyline {
                blend_mode: BlendMode::Multiply,
                ..
            } => {
                flush_vector_overlay(canvas, &mut pending_ops, &mut dirty_bounds, clip_rect)?;
                apply_multiply_polyline(canvas, op, clip_rect)?;
                idx += 1;
            }
            other => {
                if let Some(op_box) = op_dirty_bounds(other)
                    .and_then(|bounds| clamp_f32_bounds(bounds, width, height))
                {
                    if clip_rect.is_some_and(|clip_r| intersect_rect(op_box, clip_r).is_none()) {
                        idx += 1;
                        continue;
                    }
                    pending_ops.push(other);
                    dirty_bounds = Some(match dirty_bounds {
                        Some(existing) => union_rect(existing, op_box),
                        None => op_box,
                    });
                }
                idx += 1;
            }
        }
    }
    flush_vector_overlay(canvas, &mut pending_ops, &mut dirty_bounds, clip_rect)?;
    Ok(())
}
