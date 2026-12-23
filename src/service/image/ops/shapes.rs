//! Direct `tiny_skia` path construction and rasterization for pure geometric annotations.

use resvg::tiny_skia;

use super::{
    RasterOp, StrokeStyle,
    vector::{finite_slice, normalize_rect},
};

const CORNER_ARC_KAPPA: f32 = 0.552_284_8;

pub(super) const fn open_stroke_line_cap(style: StrokeStyle) -> tiny_skia::LineCap {
    match style {
        StrokeStyle::Dashed => tiny_skia::LineCap::Butt,
        StrokeStyle::Solid | StrokeStyle::Dotted => tiny_skia::LineCap::Round,
    }
}

pub(super) fn solid_paint(color: [u8; 4]) -> tiny_skia::Paint<'static> {
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
    paint
}

fn stroke_dash(style: StrokeStyle, stroke_width: f32) -> Option<tiny_skia::StrokeDash> {
    let sw = stroke_width.max(1.0);
    match style {
        StrokeStyle::Solid => None,
        StrokeStyle::Dashed => tiny_skia::StrokeDash::new(vec![sw * 3.0, sw * 2.0], 0.0),
        StrokeStyle::Dotted => {
            tiny_skia::StrokeDash::new(vec![(sw * 0.1).max(0.25), sw * 2.0], 0.0)
        }
    }
}

fn open_stroke(stroke_width: f32, style: StrokeStyle) -> tiny_skia::Stroke {
    let sw = stroke_width.max(1.0);
    tiny_skia::Stroke {
        width: sw,
        line_cap: open_stroke_line_cap(style),
        dash: stroke_dash(style, sw),
        ..tiny_skia::Stroke::default()
    }
}

fn closed_stroke(stroke_width: f32, style: StrokeStyle, round_linejoin: bool) -> tiny_skia::Stroke {
    let sw = stroke_width.max(1.0);
    tiny_skia::Stroke {
        width: sw,
        line_cap: if style == StrokeStyle::Dotted {
            tiny_skia::LineCap::Round
        } else {
            tiny_skia::LineCap::Butt
        },
        line_join: if round_linejoin {
            tiny_skia::LineJoin::Round
        } else {
            tiny_skia::LineJoin::Miter
        },
        dash: stroke_dash(style, sw),
        ..tiny_skia::Stroke::default()
    }
}

pub(super) fn build_rounded_rect_path(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    corner_radius: f32,
) -> Option<tiny_skia::Path> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let r = corner_radius.clamp(0.0, width.min(height) * 0.5);
    if r <= 0.0 {
        return tiny_skia::Rect::from_xywh(x, y, width, height)
            .map(tiny_skia::PathBuilder::from_rect);
    }
    let k = r * CORNER_ARC_KAPPA;
    let x0 = x;
    let y0 = y;
    let x1 = x + width;
    let y1 = y + height;
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(x0 + r, y0);
    pb.line_to(x1 - r, y0);
    pb.cubic_to(x1 - r + k, y0, x1, y0 + r - k, x1, y0 + r);
    pb.line_to(x1, y1 - r);
    pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    pb.line_to(x0 + r, y1);
    pb.cubic_to(x0 + r - k, y1, x0, y1 - r + k, x0, y1 - r);
    pb.line_to(x0, y0 + r);
    pb.cubic_to(x0, y0 + r - k, x0 + r - k, y0, x0 + r, y0);
    pb.close();
    pb.finish()
}

pub(super) fn build_ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<tiny_skia::Path> {
    tiny_skia::Rect::from_xywh(cx - rx, cy - ry, rx * 2.0, ry * 2.0)
        .and_then(tiny_skia::PathBuilder::from_oval)
}

pub(super) fn fill_rounded_rect(
    pixmap: &mut tiny_skia::Pixmap,
    bounds: [f32; 4],
    corner_radius: f32,
    color: [u8; 4],
    transform: tiny_skia::Transform,
) {
    if color[3] == 0 {
        return;
    }
    if let Some(path) =
        build_rounded_rect_path(bounds[0], bounds[1], bounds[2], bounds[3], corner_radius)
    {
        pixmap.fill_path(
            &path,
            &solid_paint(color),
            tiny_skia::FillRule::Winding,
            transform,
            None,
        );
    }
}

pub(super) fn draw_polyline(
    pixmap: &mut tiny_skia::Pixmap,
    points: &[[f32; 2]],
    color: [u8; 4],
    stroke_width: f32,
    opacity: f32,
    transform: tiny_skia::Transform,
) -> bool {
    if points.is_empty()
        || !finite_slice(&[stroke_width, opacity])
        || points
            .iter()
            .any(|p| !p[0].is_finite() || !p[1].is_finite())
    {
        return false;
    }
    let alpha = (f32::from(color[3]) * opacity.clamp(0.0, 1.0))
        .round()
        .clamp(0.0, 255.0) as u8;
    if alpha == 0 {
        return false;
    }
    let paint = solid_paint([color[0], color[1], color[2], alpha]);
    let sw = stroke_width.max(1.0);
    let first = points[0];
    if points
        .iter()
        .all(|pt| (pt[0] - first[0]).hypot(pt[1] - first[1]) < 1e-3)
    {
        if let Some(circle) = tiny_skia::PathBuilder::from_circle(first[0], first[1], sw * 0.5) {
            pixmap.fill_path(
                &circle,
                &paint,
                tiny_skia::FillRule::Winding,
                transform,
                None,
            );
            return true;
        }
        return false;
    }
    let mut pb = tiny_skia::PathBuilder::new();
    if points.len() == 2 {
        pb.move_to(points[0][0], points[0][1]);
        pb.line_to(points[1][0], points[1][1]);
    } else {
        // Midpoint quadratic Bezier smoothing stays within the points' convex hull,
        // preserving conservative dirty bounds while eliminating polygonal corners.
        pb.move_to(points[0][0], points[0][1]);
        let first_mid = [
            (points[0][0] + points[1][0]) * 0.5,
            (points[0][1] + points[1][1]) * 0.5,
        ];
        pb.line_to(first_mid[0], first_mid[1]);
        for idx in 1..points.len() - 1 {
            let ctrl = points[idx];
            let next = points[idx + 1];
            let mid = [(ctrl[0] + next[0]) * 0.5, (ctrl[1] + next[1]) * 0.5];
            pb.quad_to(ctrl[0], ctrl[1], mid[0], mid[1]);
        }
        let last = points[points.len() - 1];
        pb.line_to(last[0], last[1]);
    }
    if let Some(path) = pb.finish() {
        let stroke = tiny_skia::Stroke {
            width: sw,
            line_cap: tiny_skia::LineCap::Round,
            line_join: tiny_skia::LineJoin::Round,
            ..tiny_skia::Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, transform, None);
        return true;
    }
    false
}

pub(super) fn draw_geometry_op(
    pixmap: &mut tiny_skia::Pixmap,
    op: &RasterOp,
    transform: tiny_skia::Transform,
) {
    match op {
        RasterOp::Line {
            start,
            end,
            color,
            stroke_width,
            stroke_style,
        } => {
            if !finite_slice(&[start[0], start[1], end[0], end[1], *stroke_width]) || color[3] == 0
            {
                return;
            }
            let mut pb = tiny_skia::PathBuilder::new();
            pb.move_to(start[0], start[1]);
            pb.line_to(end[0], end[1]);
            if let Some(path) = pb.finish() {
                let stroke = open_stroke(*stroke_width, *stroke_style);
                pixmap.stroke_path(&path, &solid_paint(*color), &stroke, transform, None);
            }
        }
        RasterOp::Arrow {
            start,
            end,
            color,
            stroke_width,
            stroke_style,
        } => {
            if !finite_slice(&[start[0], start[1], end[0], end[1], *stroke_width]) || color[3] == 0
            {
                return;
            }
            let sw = stroke_width.max(1.0);
            let dx = end[0] - start[0];
            let dy = end[1] - start[1];
            let len = dx.hypot(dy);
            if !len.is_finite() || len < 1e-3 {
                return;
            }
            let ux = dx / len;
            let uy = dy / len;
            let head = (sw * 3.5).clamp(10.0, 32.0).min(len * 0.85);
            let wing = head * 0.55;
            let bx = end[0] - ux * head;
            let by = end[1] - uy * head;
            let p1x = bx - uy * wing;
            let p1y = by + ux * wing;
            let p2x = bx + uy * wing;
            let p2y = by - ux * wing;
            let line_end_x = end[0] - ux * (head * 0.7);
            let line_end_y = end[1] - uy * (head * 0.7);
            let paint = solid_paint(*color);

            let mut shaft_pb = tiny_skia::PathBuilder::new();
            shaft_pb.move_to(start[0], start[1]);
            shaft_pb.line_to(line_end_x, line_end_y);
            if let Some(shaft) = shaft_pb.finish() {
                let stroke = open_stroke(sw, *stroke_style);
                pixmap.stroke_path(&shaft, &paint, &stroke, transform, None);
            }

            let mut head_pb = tiny_skia::PathBuilder::new();
            head_pb.move_to(end[0], end[1]);
            head_pb.line_to(p1x, p1y);
            head_pb.line_to(p2x, p2y);
            head_pb.close();
            if let Some(triangle) = head_pb.finish() {
                pixmap.fill_path(
                    &triangle,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    transform,
                    None,
                );
            }
        }
        RasterOp::Rect {
            x,
            y,
            width,
            height,
            color,
            stroke_width,
            stroke_style,
            corner_radius,
            fill,
        } => {
            if !finite_slice(&[*x, *y, *width, *height, *stroke_width, *corner_radius]) {
                return;
            }
            let (nx, ny, nw, nh) = normalize_rect(*x, *y, *width, *height);
            let Some(path) = build_rounded_rect_path(nx, ny, nw, nh, *corner_radius) else {
                return;
            };
            if let Some(fill_color) = fill.filter(|c| c[3] > 0) {
                pixmap.fill_path(
                    &path,
                    &solid_paint(fill_color),
                    tiny_skia::FillRule::Winding,
                    transform,
                    None,
                );
            }
            if *stroke_width > 0.0 && color[3] > 0 {
                let stroke = closed_stroke(*stroke_width, *stroke_style, true);
                pixmap.stroke_path(&path, &solid_paint(*color), &stroke, transform, None);
            }
        }
        RasterOp::Ellipse {
            x,
            y,
            width,
            height,
            color,
            stroke_width,
            stroke_style,
            fill,
        } => {
            if !finite_slice(&[*x, *y, *width, *height, *stroke_width]) {
                return;
            }
            let (nx, ny, nw, nh) = normalize_rect(*x, *y, *width, *height);
            let cx = nx + nw * 0.5;
            let cy = ny + nh * 0.5;
            let rx = (nw * 0.5).max(0.5);
            let ry = (nh * 0.5).max(0.5);
            let Some(path) = build_ellipse_path(cx, cy, rx, ry) else {
                return;
            };
            if let Some(fill_color) = fill.filter(|c| c[3] > 0) {
                pixmap.fill_path(
                    &path,
                    &solid_paint(fill_color),
                    tiny_skia::FillRule::Winding,
                    transform,
                    None,
                );
            }
            if *stroke_width > 0.0 && color[3] > 0 {
                let stroke = closed_stroke(*stroke_width, *stroke_style, false);
                pixmap.stroke_path(&path, &solid_paint(*color), &stroke, transform, None);
            }
        }
        RasterOp::Polyline {
            points,
            color,
            stroke_width,
            opacity,
            ..
        } => {
            draw_polyline(pixmap, points, *color, *stroke_width, *opacity, transform);
        }
        RasterOp::StepBadge {
            center,
            radius,
            fill,
            ..
        } => {
            if !finite_slice(&[center[0], center[1], *radius]) || fill[3] == 0 {
                return;
            }
            let r = radius.max(8.0);
            if let Some(circle) = tiny_skia::PathBuilder::from_circle(center[0], center[1], r) {
                pixmap.fill_path(
                    &circle,
                    &solid_paint(*fill),
                    tiny_skia::FillRule::Winding,
                    transform,
                    None,
                );
            }
        }
        RasterOp::Text { .. }
        | RasterOp::Mosaic { .. }
        | RasterOp::GaussianBlur { .. }
        | RasterOp::SolidFill { .. }
        | RasterOp::Spotlight { .. } => {}
    }
}
