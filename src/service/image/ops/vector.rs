//! Vector geometry bounds, clipping math, and SVG text layout measurement.

use super::{super::PixelRect, RasterOp};

/// Measures the tight SVG layout bounds `[x, y, width, height]` for [`RasterOp::Text`].
///
/// Uses `usvg::Tree` font layout without allocating a pixel surface, falling back to
/// deterministic proportional metrics when no system fonts are available.
pub fn measure_text_bounds(position: [f32; 2], content: &str, font_size: f32) -> Option<[f32; 4]> {
    measure_text_bounds_in_family(position, content, font_size, "sans-serif")
}

pub fn measure_text_bounds_in_family(
    position: [f32; 2],
    content: &str,
    font_size: f32,
    family: &str,
) -> Option<[f32; 4]> {
    if content.trim().is_empty() || !finite_slice(&[position[0], position[1], font_size]) {
        return None;
    }
    crate::service::fonts::SystemFonts::with_current(|fonts| {
        fonts
            .svg()
            .measure_text(position, content, font_size, family)
    })
}

pub(super) fn op_dirty_bounds(op: &RasterOp) -> Option<(f32, f32, f32, f32)> {
    match op {
        RasterOp::Line {
            start,
            end,
            stroke_width,
            ..
        } => {
            if !finite_slice(&[start[0], start[1], end[0], end[1], *stroke_width]) {
                return None;
            }
            let pad = stroke_width.max(1.0) * 0.5 + 2.0;
            Some((
                start[0].min(end[0]) - pad,
                start[1].min(end[1]) - pad,
                start[0].max(end[0]) + pad,
                start[1].max(end[1]) + pad,
            ))
        }
        RasterOp::Arrow {
            start,
            end,
            stroke_width,
            ..
        } => {
            if !finite_slice(&[start[0], start[1], end[0], end[1], *stroke_width]) {
                return None;
            }
            let len = (end[0] - start[0]).hypot(end[1] - start[1]);
            if !len.is_finite() || len < 1e-3 {
                return None;
            }
            let sw = stroke_width.max(1.0);
            let head = (sw * 3.5).clamp(10.0, 32.0).min(len * 0.85);
            let wing = head * 0.55;
            let pad = wing.max(sw * 0.5) + 2.0;
            Some((
                start[0].min(end[0]) - pad,
                start[1].min(end[1]) - pad,
                start[0].max(end[0]) + pad,
                start[1].max(end[1]) + pad,
            ))
        }
        RasterOp::Rect {
            x,
            y,
            width,
            height,
            color,
            stroke_width,
            corner_radius,
            ..
        } => {
            if !finite_slice(&[*x, *y, *width, *height, *stroke_width, *corner_radius]) {
                return None;
            }
            let (nx, ny, nw, nh) = normalize_rect(*x, *y, *width, *height);
            let pad = if *stroke_width > 0.0 && color[3] > 0 {
                stroke_width.max(1.0) * 0.5 + 2.0
            } else {
                2.0
            };
            Some((nx - pad, ny - pad, nx + nw + pad, ny + nh + pad))
        }
        RasterOp::Ellipse {
            x,
            y,
            width,
            height,
            color,
            stroke_width,
            ..
        } => {
            if !finite_slice(&[*x, *y, *width, *height, *stroke_width]) {
                return None;
            }
            let (nx, ny, nw, nh) = normalize_rect(*x, *y, *width, *height);
            let pad = if *stroke_width > 0.0 && color[3] > 0 {
                stroke_width.max(1.0) * 0.5 + 2.0
            } else {
                2.0
            };
            Some((nx - pad, ny - pad, nx + nw + pad, ny + nh + pad))
        }
        RasterOp::Polyline {
            points,
            stroke_width,
            opacity,
            ..
        } => {
            if points.is_empty()
                || !finite_slice(&[*stroke_width, *opacity])
                || points
                    .iter()
                    .any(|p| !p[0].is_finite() || !p[1].is_finite())
            {
                return None;
            }
            let mut min_x = f32::INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            for pt in points {
                min_x = min_x.min(pt[0]);
                min_y = min_y.min(pt[1]);
                max_x = max_x.max(pt[0]);
                max_y = max_y.max(pt[1]);
            }
            let pad = stroke_width.max(1.0) * 0.5 + 2.0;
            Some((min_x - pad, min_y - pad, max_x + pad, max_y + pad))
        }
        RasterOp::StepBadge { center, radius, .. } => {
            if !finite_slice(&[center[0], center[1], *radius]) {
                return None;
            }
            let r = radius.max(8.0) + 3.0;
            Some((center[0] - r, center[1] - r, center[0] + r, center[1] + r))
        }
        RasterOp::Text {
            family,
            position,
            content,
            font_size,
            background,
            outline,
            ..
        } => {
            let [x, y, w, h] =
                measure_text_bounds_in_family(*position, content, *font_size, family)?;
            let size = font_size.max(8.0);
            let (bg_x, bg_y) = if background.is_some_and(|c| c[3] > 0) {
                (size * 0.35, size * 0.2)
            } else {
                (0.0, 0.0)
            };
            let out_half = outline
                .filter(|(c, ow)| c[3] > 0 && ow.is_finite() && *ow > 0.0)
                .map_or(0.0, |(_, ow)| ow * 0.5);
            let pad_x = 4.0 + bg_x.max(out_half);
            let pad_y = 4.0 + bg_y.max(out_half);
            Some((x - pad_x, y - pad_y, x + w + pad_x, y + h + pad_y))
        }
        RasterOp::Mosaic { .. }
        | RasterOp::GaussianBlur { .. }
        | RasterOp::SolidFill { .. }
        | RasterOp::Spotlight { .. } => None,
    }
}

pub(super) fn clip_target(rect: PixelRect, clip: Option<PixelRect>) -> Option<PixelRect> {
    match clip {
        Some(clip_rect) => intersect_rect(rect, clip_rect),
        None => Some(rect),
    }
}

pub(super) fn clamp_f32_bounds(
    (min_x, min_y, max_x, max_y): (f32, f32, f32, f32),
    bounds_w: u32,
    bounds_h: u32,
) -> Option<PixelRect> {
    let bw = bounds_w as f32;
    let bh = bounds_h as f32;
    let x0 = min_x.floor().clamp(0.0, bw) as u32;
    let y0 = min_y.floor().clamp(0.0, bh) as u32;
    let x1 = max_x.ceil().clamp(0.0, bw) as u32;
    let y1 = max_y.ceil().clamp(0.0, bh) as u32;
    let width = x1.saturating_sub(x0);
    let height = y1.saturating_sub(y0);
    (width > 0 && height > 0).then(|| PixelRect::new(x0, y0, width, height))
}

pub(super) fn union_rect(a: PixelRect, b: PixelRect) -> PixelRect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = a.right().max(b.right());
    let y1 = a.bottom().max(b.bottom());
    PixelRect::new(x0, y0, x1 - x0, y1 - y0)
}

pub(super) fn intersect_rect(a: PixelRect, b: PixelRect) -> Option<PixelRect> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.right().min(b.right());
    let y1 = a.bottom().min(b.bottom());
    let width = x1.saturating_sub(x0);
    let height = y1.saturating_sub(y0);
    (width > 0 && height > 0).then_some(PixelRect::new(x0, y0, width, height))
}

pub(super) fn finite_slice(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite())
}

pub(super) fn normalize_rect(x: f32, y: f32, width: f32, height: f32) -> (f32, f32, f32, f32) {
    let (nx, nw) = if width < 0.0 {
        (x + width, -width)
    } else {
        (x, width)
    };
    let (ny, nh) = if height < 0.0 {
        (y + height, -height)
    } else {
        (y, height)
    };
    (nx, ny, nw, nh)
}
