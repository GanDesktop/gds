//! SVG markup emission and `resvg` overlay rasterization onto the RGBA8 canvas.

use std::fmt::Write as _;

use image::RgbaImage;
use resvg::{tiny_skia, usvg};

use crate::service::svg::{svg_hex, write_text_svg_elements};

use super::{
    super::{Error, PixelRect, system_fonts},
    RasterOp,
    redact::blend_premultiplied_over,
    vector::{clip_target, finite_slice, normalize_rect},
};

pub(super) fn flush_svg_overlay(
    canvas: &mut RgbaImage,
    svg_body: &mut String,
    dirty_bounds: &mut Option<PixelRect>,
    clip_rect: Option<PixelRect>,
) -> Result<(), Error> {
    let Some(render_rect) = dirty_bounds.take() else {
        svg_body.clear();
        return Ok(());
    };
    let Some(blit_rect) = clip_target(render_rect, clip_rect) else {
        svg_body.clear();
        return Ok(());
    };
    if svg_body.is_empty() {
        return Ok(());
    }

    // Rasterize the unclipped union of intersecting ops (`render_rect`) before slicing `blit_rect`:
    // clipping the SVG pixmap to `blit_rect` alters `tiny-skia` edge clipping and `resvg`'s
    // `max_bbox`, causing subpixel anti-aliasing seams on sliced curves/strokes/glyphs.
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"{} {} {} {}\">{svg_body}</svg>",
        render_rect.width,
        render_rect.height,
        render_rect.x,
        render_rect.y,
        render_rect.width,
        render_rect.height
    );
    let mut options = usvg::Options::default();
    if svg_body.contains("<text") {
        options.fontdb = system_fonts();
    }
    svg_body.clear();
    let tree = usvg::Tree::from_data(svg.as_bytes(), &options)?;
    let mut pixmap =
        tiny_skia::Pixmap::new(render_rect.width, render_rect.height).ok_or(Error::TooLarge {
            limit_bytes: u64::from(u32::MAX),
            actual_bytes: u64::from(render_rect.width)
                .saturating_mul(u64::from(render_rect.height))
                .saturating_mul(4),
        })?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );

    // Blend premultiplied dirty-region overlay pixmap over Straight RGBA8 destination canvas.
    let canvas_w = canvas.width() as usize;
    let dst: &mut [u8] = canvas.as_mut();
    let pixels = pixmap.pixels();
    let pixmap_w = render_rect.width as usize;
    let x_off = (blit_rect.x - render_rect.x) as usize;
    let y_off = (blit_rect.y - render_rect.y) as usize;
    let blit_w = blit_rect.width as usize;

    for row in 0..blit_rect.height as usize {
        let src_row_start = (y_off + row) * pixmap_w + x_off;
        let src_row = &pixels[src_row_start..src_row_start + blit_w];
        let dst_row_start = ((blit_rect.y as usize + row) * canvas_w + blit_rect.x as usize) * 4;
        for (col, src) in src_row.iter().enumerate() {
            let sa = src.alpha();
            if sa == 0 {
                continue;
            }
            let off = dst_row_start + col * 4;
            if sa == 255 {
                dst[off] = src.red();
                dst[off + 1] = src.green();
                dst[off + 2] = src.blue();
                dst[off + 3] = 255;
            } else {
                blend_premultiplied_over(
                    &mut dst[off..off + 4],
                    f32::from(src.red()),
                    f32::from(src.green()),
                    f32::from(src.blue()),
                    f32::from(sa),
                );
            }
        }
    }
    Ok(())
}

pub(super) fn append_svg_op(out: &mut String, op: &RasterOp) {
    match op {
        RasterOp::Line {
            start,
            end,
            color,
            stroke_width,
        } => {
            if !finite_slice(&[start[0], start[1], end[0], end[1], *stroke_width]) {
                return;
            }
            let _ = write!(
                out,
                "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{}\" stroke-opacity=\"{:.3}\" stroke-width=\"{}\" stroke-linecap=\"round\"/>",
                start[0],
                start[1],
                end[0],
                end[1],
                svg_hex(*color),
                f32::from(color[3]) / 255.0,
                stroke_width.max(1.0)
            );
        }
        RasterOp::Arrow {
            start,
            end,
            color,
            stroke_width,
        } => {
            if !finite_slice(&[start[0], start[1], end[0], end[1], *stroke_width]) {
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
            let hex = svg_hex(*color);
            let alpha = f32::from(color[3]) / 255.0;
            let _ = write!(
                out,
                "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{hex}\" stroke-opacity=\"{alpha:.3}\" stroke-width=\"{sw}\" stroke-linecap=\"round\"/>\
                 <polygon points=\"{},{} {},{} {},{}\" fill=\"{hex}\" fill-opacity=\"{alpha:.3}\"/>",
                start[0], start[1], line_end_x, line_end_y, end[0], end[1], p1x, p1y, p2x, p2y
            );
        }
        RasterOp::Rect {
            x,
            y,
            width,
            height,
            color,
            stroke_width,
            fill,
        } => {
            if !finite_slice(&[*x, *y, *width, *height, *stroke_width]) {
                return;
            }
            let (nx, ny, nw, nh) = normalize_rect(*x, *y, *width, *height);
            let fill_attr = fill
                .map(|c| {
                    format!(
                        "fill=\"{}\" fill-opacity=\"{:.3}\"",
                        svg_hex(c),
                        f32::from(c[3]) / 255.0
                    )
                })
                .unwrap_or_else(|| "fill=\"none\"".to_owned());
            let _ = write!(
                out,
                "<rect x=\"{nx}\" y=\"{ny}\" width=\"{nw}\" height=\"{nh}\" {fill_attr} stroke=\"{}\" stroke-opacity=\"{:.3}\" stroke-width=\"{}\" stroke-linejoin=\"round\"/>",
                svg_hex(*color),
                f32::from(color[3]) / 255.0,
                stroke_width.max(1.0)
            );
        }
        RasterOp::Ellipse {
            x,
            y,
            width,
            height,
            color,
            stroke_width,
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
            let fill_attr = fill
                .map(|c| {
                    format!(
                        "fill=\"{}\" fill-opacity=\"{:.3}\"",
                        svg_hex(c),
                        f32::from(c[3]) / 255.0
                    )
                })
                .unwrap_or_else(|| "fill=\"none\"".to_owned());
            let _ = write!(
                out,
                "<ellipse cx=\"{cx}\" cy=\"{cy}\" rx=\"{rx}\" ry=\"{ry}\" {fill_attr} stroke=\"{}\" stroke-opacity=\"{:.3}\" stroke-width=\"{}\"/>",
                svg_hex(*color),
                f32::from(color[3]) / 255.0,
                stroke_width.max(1.0)
            );
        }
        RasterOp::Polyline {
            points,
            color,
            stroke_width,
            opacity,
        } => {
            if points.is_empty()
                || !finite_slice(&[*stroke_width, *opacity])
                || points
                    .iter()
                    .any(|p| !p[0].is_finite() || !p[1].is_finite())
            {
                return;
            }
            let sw = stroke_width.max(1.0);
            let hex = svg_hex(*color);
            let alpha = (f32::from(color[3]) / 255.0) * opacity.clamp(0.0, 1.0);
            let first = points[0];
            if points
                .iter()
                .all(|pt| (pt[0] - first[0]).hypot(pt[1] - first[1]) < 1e-3)
            {
                let _ = write!(
                    out,
                    "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{hex}\" fill-opacity=\"{alpha:.3}\"/>",
                    first[0],
                    first[1],
                    sw * 0.5,
                );
                return;
            }
            if points.len() == 2 {
                let _ = write!(
                    out,
                    "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{hex}\" stroke-opacity=\"{alpha:.3}\" stroke-width=\"{sw}\" stroke-linecap=\"round\"/>",
                    points[0][0], points[0][1], points[1][0], points[1][1],
                );
                return;
            }
            // Midpoint quadratic Bezier smoothing stays within the points' convex hull,
            // preserving conservative dirty bounds while eliminating polygonal corners.
            let _ = write!(out, "<path d=\"M {},{}", points[0][0], points[0][1]);
            let first_mid = [
                (points[0][0] + points[1][0]) * 0.5,
                (points[0][1] + points[1][1]) * 0.5,
            ];
            let _ = write!(out, " L {},{}", first_mid[0], first_mid[1]);
            for idx in 1..points.len() - 1 {
                let ctrl = points[idx];
                let next = points[idx + 1];
                let mid = [(ctrl[0] + next[0]) * 0.5, (ctrl[1] + next[1]) * 0.5];
                let _ = write!(out, " Q {},{} {},{}", ctrl[0], ctrl[1], mid[0], mid[1]);
            }
            let last = points[points.len() - 1];
            let _ = write!(
                out,
                " L {},{}\" fill=\"none\" stroke=\"{hex}\" stroke-opacity=\"{alpha:.3}\" stroke-width=\"{sw}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
                last[0], last[1],
            );
        }
        RasterOp::StepBadge {
            center,
            number,
            radius,
            fill,
            text_color,
        } => {
            if !finite_slice(&[center[0], center[1], *radius]) {
                return;
            }
            let r = radius.max(8.0);
            let digits = (number.checked_ilog10().unwrap_or(0) + 1) as f32;
            let font_size = (r * 1.1).min(r * 2.6 / digits);
            let _ = write!(
                out,
                "<circle cx=\"{}\" cy=\"{}\" r=\"{r}\" fill=\"{}\" fill-opacity=\"{:.3}\"/>\
                 <text x=\"{}\" y=\"{}\" text-anchor=\"middle\" dominant-baseline=\"central\" font-size=\"{font_size}\" font-weight=\"700\" font-family=\"sans-serif\" fill=\"{}\" fill-opacity=\"{:.3}\">{number}</text>",
                center[0],
                center[1],
                svg_hex(*fill),
                f32::from(fill[3]) / 255.0,
                center[0],
                center[1],
                svg_hex(*text_color),
                f32::from(text_color[3]) / 255.0
            );
        }
        RasterOp::Text {
            family,
            position,
            content,
            font_size,
            color,
        } => {
            write_text_svg_elements(out, *position, content, *font_size, family, *color);
        }
        RasterOp::Mosaic { .. } | RasterOp::GaussianBlur { .. } | RasterOp::SolidFill { .. } => {}
    }
}
