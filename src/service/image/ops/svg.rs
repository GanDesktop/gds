//! SVG markup emission and `resvg` overlay rasterization onto the RGBA8 canvas.

use std::fmt::{self, Write as _};

use image::RgbaImage;
use resvg::{tiny_skia, usvg};

use crate::service::svg::write_text_svg_elements_styled;

use super::{
    super::{Error, PixelRect, system_fonts},
    RasterOp, SpotlightShape, StrokeStyle,
    redact::{apply_solid_fill, blend_premultiplied_multiply, blend_premultiplied_over},
    transform::MAX_RESIZE_RGBA_BYTES,
    vector::{
        clamp_f32_bounds, clip_target, finite_slice, intersect_rect, measure_text_bounds_in_family,
        normalize_rect, op_dirty_bounds, union_rect,
    },
};

const MAX_SPOTLIGHT_MASK_BYTES: u64 = MAX_RESIZE_RGBA_BYTES / 4;

#[derive(Clone, Copy)]
struct HexColor([u8; 4]);

impl fmt::Display for HexColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.0[0], self.0[1], self.0[2])
    }
}

const fn open_stroke_linecap(style: StrokeStyle) -> &'static str {
    match style {
        StrokeStyle::Dashed => "butt",
        StrokeStyle::Solid | StrokeStyle::Dotted => "round",
    }
}

fn write_dash_attr(out: &mut String, style: StrokeStyle, stroke_width: f32, emit_round_cap: bool) {
    let sw = stroke_width.max(1.0);
    match style {
        StrokeStyle::Solid => {}
        StrokeStyle::Dashed => {
            let _ = write!(out, " stroke-dasharray=\"{} {}\"", sw * 3.0, sw * 2.0);
        }
        StrokeStyle::Dotted => {
            let _ = write!(
                out,
                " stroke-dasharray=\"{} {}\"",
                (sw * 0.1).max(0.25),
                sw * 2.0
            );
            if emit_round_cap {
                out.push_str(" stroke-linecap=\"round\"");
            }
        }
    }
}

fn write_fill_attr(out: &mut String, fill: Option<[u8; 4]>) {
    if let Some(c) = fill {
        let _ = write!(
            out,
            "fill=\"{}\" fill-opacity=\"{:.3}\"",
            HexColor(c),
            f32::from(c[3]) / 255.0
        );
    } else {
        out.push_str("fill=\"none\"");
    }
}

fn write_stroke_attr(
    out: &mut String,
    color: [u8; 4],
    stroke_width: f32,
    stroke_style: StrokeStyle,
    round_linejoin: bool,
) {
    if stroke_width > 0.0 && color[3] > 0 {
        let sw = stroke_width.max(1.0);
        let _ = write!(
            out,
            "stroke=\"{}\" stroke-opacity=\"{:.3}\" stroke-width=\"{sw}\"",
            HexColor(color),
            f32::from(color[3]) / 255.0,
        );
        if round_linejoin {
            out.push_str(" stroke-linejoin=\"round\"");
        }
        write_dash_attr(out, stroke_style, sw, true);
    } else {
        out.push_str("stroke=\"none\"");
    }
}

fn rasterize_svg_pixmap(
    svg_body: &str,
    render_rect: PixelRect,
) -> Result<tiny_skia::Pixmap, Error> {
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
    Ok(pixmap)
}

pub(super) fn apply_multiply_polyline(
    canvas: &mut RgbaImage,
    op: &RasterOp,
    clip_rect: Option<PixelRect>,
) -> Result<(), Error> {
    let RasterOp::Polyline { color, opacity, .. } = op else {
        return Ok(());
    };
    if color[3] == 0 || !opacity.is_finite() || *opacity <= 0.0 {
        return Ok(());
    }
    let Some(render_rect) = op_dirty_bounds(op)
        .and_then(|bounds| clamp_f32_bounds(bounds, canvas.width(), canvas.height()))
    else {
        return Ok(());
    };
    let Some(blit_rect) = clip_target(render_rect, clip_rect) else {
        return Ok(());
    };
    let mut svg_body = String::new();
    append_svg_op(&mut svg_body, op);
    if svg_body.is_empty() {
        return Ok(());
    }
    let pixmap = rasterize_svg_pixmap(&svg_body, render_rect)?;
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
            blend_premultiplied_multiply(
                &mut dst[off..off + 4],
                f32::from(src.red()),
                f32::from(src.green()),
                f32::from(src.blue()),
                f32::from(sa),
            );
        }
    }
    Ok(())
}

struct SpotlightCutout {
    shape: SpotlightShape,
    nx: f32,
    ny: f32,
    nw: f32,
    nh: f32,
    corner_radius: f32,
    cutout_box: PixelRect,
}

fn spotlight_cutout_svg(cutout: &SpotlightCutout) -> String {
    let mut out = String::with_capacity(96);
    match cutout.shape {
        SpotlightShape::Rect => {
            let r = cutout
                .corner_radius
                .clamp(0.0, cutout.nw.min(cutout.nh) * 0.5);
            let _ = write!(
                out,
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"",
                cutout.nx, cutout.ny, cutout.nw, cutout.nh
            );
            if r > 0.0 {
                let _ = write!(out, " rx=\"{r}\" ry=\"{r}\"");
            }
            out.push_str(" fill=\"#ffffff\"/>");
        }
        SpotlightShape::Ellipse => {
            let cx = cutout.nx + cutout.nw * 0.5;
            let cy = cutout.ny + cutout.nh * 0.5;
            let rx = (cutout.nw * 0.5).max(0.5);
            let ry = (cutout.nh * 0.5).max(0.5);
            let _ = write!(
                out,
                "<ellipse cx=\"{cx}\" cy=\"{cy}\" rx=\"{rx}\" ry=\"{ry}\" fill=\"#ffffff\"/>"
            );
        }
    }
    out
}

pub(super) fn allocate_spotlight_mask(width: u32, height: u32) -> Result<Vec<u8>, Error> {
    let actual_bytes = u64::from(width).saturating_mul(u64::from(height));
    if actual_bytes > MAX_SPOTLIGHT_MASK_BYTES {
        return Err(Error::TooLarge {
            limit_bytes: MAX_SPOTLIGHT_MASK_BYTES,
            actual_bytes,
        });
    }
    let len = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok()?.checked_mul(w))
        .ok_or(Error::TooLarge {
            limit_bytes: MAX_SPOTLIGHT_MASK_BYTES,
            actual_bytes,
        })?;
    let mut mask = Vec::new();
    mask.try_reserve_exact(len).map_err(|_| Error::TooLarge {
        limit_bytes: MAX_SPOTLIGHT_MASK_BYTES,
        actual_bytes,
    })?;
    mask.resize(len, 0u8);
    Ok(mask)
}

fn fill_outside_strips(
    canvas: &mut RgbaImage,
    target_clip: PixelRect,
    inner: PixelRect,
    dim_color: [u8; 4],
) {
    if inner.y > target_clip.y {
        apply_solid_fill(
            canvas,
            PixelRect::new(
                target_clip.x,
                target_clip.y,
                target_clip.width,
                inner.y - target_clip.y,
            ),
            dim_color,
        );
    }
    if inner.bottom() < target_clip.bottom() {
        apply_solid_fill(
            canvas,
            PixelRect::new(
                target_clip.x,
                inner.bottom(),
                target_clip.width,
                target_clip.bottom() - inner.bottom(),
            ),
            dim_color,
        );
    }
    if inner.x > target_clip.x {
        apply_solid_fill(
            canvas,
            PixelRect::new(
                target_clip.x,
                inner.y,
                inner.x - target_clip.x,
                inner.height,
            ),
            dim_color,
        );
    }
    if inner.right() < target_clip.right() {
        apply_solid_fill(
            canvas,
            PixelRect::new(
                inner.right(),
                inner.y,
                target_clip.right() - inner.right(),
                inner.height,
            ),
            dim_color,
        );
    }
}

fn blend_spotlight_pixel(dst: &mut [u8], dim_color: [u8; 4], mask_alpha: u8) {
    let dim_cov = 255u8.saturating_sub(mask_alpha);
    if dim_cov == 0 {
        return;
    }
    if dim_cov == 255 && dim_color[3] == 255 {
        dst.copy_from_slice(&dim_color);
        return;
    }
    let dim_a = f32::from(dim_color[3]);
    let eff_sa = if dim_cov == 255 {
        dim_a
    } else {
        dim_a * (f32::from(dim_cov) / 255.0)
    };
    let eff_norm = eff_sa / 255.0;
    blend_premultiplied_over(
        dst,
        f32::from(dim_color[0]) * eff_norm,
        f32::from(dim_color[1]) * eff_norm,
        f32::from(dim_color[2]) * eff_norm,
        eff_sa,
    );
}

pub(super) fn apply_spotlights(
    canvas: &mut RgbaImage,
    ops: &[RasterOp],
    clip_rect: Option<PixelRect>,
) -> Result<(), Error> {
    let canvas_w = canvas.width();
    let canvas_h = canvas.height();
    let target_clip = clip_rect.unwrap_or_else(|| PixelRect::new(0, 0, canvas_w, canvas_h));

    let mut dim_color = [0u8; 4];
    let mut active_cutouts = Vec::with_capacity(ops.len());
    for op in ops {
        let RasterOp::Spotlight {
            shape,
            x,
            y,
            width,
            height,
            corner_radius,
            dim_color: op_dim,
        } = *op
        else {
            continue;
        };
        if !finite_slice(&[x, y, width, height, corner_radius]) {
            continue;
        }
        if op_dim[3] >= dim_color[3] && op_dim[3] > 0 {
            dim_color = op_dim;
        }
        let (nx, ny, nw, nh) = normalize_rect(x, y, width, height);
        if let Some(cutout_box) = clamp_f32_bounds(
            (nx - 2.0, ny - 2.0, nx + nw + 2.0, ny + nh + 2.0),
            canvas_w,
            canvas_h,
        ) && intersect_rect(target_clip, cutout_box).is_some()
        {
            active_cutouts.push(SpotlightCutout {
                shape,
                nx,
                ny,
                nw,
                nh,
                corner_radius,
                cutout_box,
            });
        }
    }
    if dim_color[3] == 0 {
        return Ok(());
    }
    if active_cutouts.is_empty() {
        apply_solid_fill(canvas, target_clip, dim_color);
        return Ok(());
    }

    // Fast path for a single cutout intersecting `target_clip`: zero mask allocation.
    if active_cutouts.len() == 1 {
        let cutout = &active_cutouts[0];
        let Some(inner) = intersect_rect(target_clip, cutout.cutout_box) else {
            apply_solid_fill(canvas, target_clip, dim_color);
            return Ok(());
        };
        fill_outside_strips(canvas, target_clip, inner, dim_color);
        let pixmap = rasterize_svg_pixmap(&spotlight_cutout_svg(cutout), cutout.cutout_box)?;
        let pixels = pixmap.pixels();
        let pixmap_w = cutout.cutout_box.width as usize;
        let x_off = (inner.x - cutout.cutout_box.x) as usize;
        let y_off = (inner.y - cutout.cutout_box.y) as usize;
        let inner_w = inner.width as usize;
        let dst: &mut [u8] = canvas.as_mut();
        let stride = canvas_w as usize;

        for row in 0..inner.height as usize {
            let mask_row_start = (y_off + row) * pixmap_w + x_off;
            let mask_row = &pixels[mask_row_start..mask_row_start + inner_w];
            let dst_row_start = ((inner.y as usize + row) * stride + inner.x as usize) * 4;
            for (col, mask_px) in mask_row.iter().enumerate() {
                let off = dst_row_start + col * 4;
                blend_spotlight_pixel(&mut dst[off..off + 4], dim_color, mask_px.alpha());
            }
        }
        return Ok(());
    }

    // Multi-cutout union: dim outside `inner` with zero-alloc strips, then union each unclipped
    // cutout's alpha into a minimal mask over `inner` so clipped vs full rendering is bit-exact.
    let mut inner_opt: Option<PixelRect> = None;
    for cutout in &active_cutouts {
        if let Some(hit) = intersect_rect(target_clip, cutout.cutout_box) {
            inner_opt = Some(match inner_opt {
                Some(acc) => union_rect(acc, hit),
                None => hit,
            });
        }
    }
    let Some(inner) = inner_opt else {
        apply_solid_fill(canvas, target_clip, dim_color);
        return Ok(());
    };
    fill_outside_strips(canvas, target_clip, inner, dim_color);

    let inner_w = inner.width as usize;
    let inner_h = inner.height as usize;
    let mut mask = allocate_spotlight_mask(inner.width, inner.height)?;

    for cutout in &active_cutouts {
        let Some(overlap) = intersect_rect(inner, cutout.cutout_box) else {
            continue;
        };
        let pixmap = rasterize_svg_pixmap(&spotlight_cutout_svg(cutout), cutout.cutout_box)?;
        let pixels = pixmap.pixels();
        let pixmap_w = cutout.cutout_box.width as usize;
        let src_x = (overlap.x - cutout.cutout_box.x) as usize;
        let src_y = (overlap.y - cutout.cutout_box.y) as usize;
        let dst_x = (overlap.x - inner.x) as usize;
        let dst_y = (overlap.y - inner.y) as usize;
        let ov_w = overlap.width as usize;

        for row in 0..overlap.height as usize {
            let src_start = (src_y + row) * pixmap_w + src_x;
            let dst_start = (dst_y + row) * inner_w + dst_x;
            for col in 0..ov_w {
                let sa = pixels[src_start + col].alpha();
                if sa == 0 {
                    continue;
                }
                let d = mask[dst_start + col];
                mask[dst_start + col] = if d == 0 {
                    sa
                } else if sa == 255 || d == 255 {
                    255
                } else {
                    255 - ((u16::from(255 - sa) * u16::from(255 - d) + 127) / 255) as u8
                };
            }
        }
    }

    let dst: &mut [u8] = canvas.as_mut();
    let stride = canvas_w as usize;
    for row in 0..inner_h {
        let mask_row = &mask[row * inner_w..(row + 1) * inner_w];
        let dst_row_start = ((inner.y as usize + row) * stride + inner.x as usize) * 4;
        for (col, &mask_alpha) in mask_row.iter().enumerate() {
            let off = dst_row_start + col * 4;
            blend_spotlight_pixel(&mut dst[off..off + 4], dim_color, mask_alpha);
        }
    }
    Ok(())
}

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
    let pixmap = rasterize_svg_pixmap(svg_body, render_rect)?;
    svg_body.clear();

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
            stroke_style,
        } => {
            if !finite_slice(&[start[0], start[1], end[0], end[1], *stroke_width]) {
                return;
            }
            let sw = stroke_width.max(1.0);
            let linecap = open_stroke_linecap(*stroke_style);
            let _ = write!(
                out,
                "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{}\" stroke-opacity=\"{:.3}\" stroke-width=\"{sw}\" stroke-linecap=\"{linecap}\"",
                start[0],
                start[1],
                end[0],
                end[1],
                HexColor(*color),
                f32::from(color[3]) / 255.0,
            );
            write_dash_attr(out, *stroke_style, sw, false);
            out.push_str("/>");
        }
        RasterOp::Arrow {
            start,
            end,
            color,
            stroke_width,
            stroke_style,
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
            let hex = HexColor(*color);
            let alpha = f32::from(color[3]) / 255.0;
            let linecap = open_stroke_linecap(*stroke_style);
            let _ = write!(
                out,
                "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{hex}\" stroke-opacity=\"{alpha:.3}\" stroke-width=\"{sw}\" stroke-linecap=\"{linecap}\"",
                start[0], start[1], line_end_x, line_end_y,
            );
            write_dash_attr(out, *stroke_style, sw, false);
            let _ = write!(
                out,
                "/><polygon points=\"{},{} {},{} {},{}\" fill=\"{hex}\" fill-opacity=\"{alpha:.3}\"/>",
                end[0], end[1], p1x, p1y, p2x, p2y,
            );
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
            let r = corner_radius.clamp(0.0, nw.min(nh) * 0.5);
            let _ = write!(
                out,
                "<rect x=\"{nx}\" y=\"{ny}\" width=\"{nw}\" height=\"{nh}\""
            );
            if r > 0.0 {
                let _ = write!(out, " rx=\"{r}\" ry=\"{r}\"");
            }
            out.push(' ');
            write_fill_attr(out, *fill);
            out.push(' ');
            write_stroke_attr(out, *color, *stroke_width, *stroke_style, true);
            out.push_str("/>");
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
            let _ = write!(
                out,
                "<ellipse cx=\"{cx}\" cy=\"{cy}\" rx=\"{rx}\" ry=\"{ry}\" "
            );
            write_fill_attr(out, *fill);
            out.push(' ');
            write_stroke_attr(out, *color, *stroke_width, *stroke_style, false);
            out.push_str("/>");
        }
        RasterOp::Polyline {
            points,
            color,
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
                return;
            }
            let sw = stroke_width.max(1.0);
            let hex = HexColor(*color);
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
                HexColor(*fill),
                f32::from(fill[3]) / 255.0,
                center[0],
                center[1],
                HexColor(*text_color),
                f32::from(text_color[3]) / 255.0
            );
        }
        RasterOp::Text {
            family,
            position,
            content,
            font_size,
            color,
            background,
            outline,
        } => {
            if let Some(bg) = background.filter(|c| c[3] > 0)
                && let Some([bx, by, bw, bh]) =
                    measure_text_bounds_in_family(*position, content, *font_size, family)
            {
                let size = font_size.max(8.0);
                let pad_x = size * 0.35;
                let pad_y = size * 0.2;
                let rx = size * 0.25;
                let _ = write!(
                    out,
                    "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"{rx}\" ry=\"{rx}\" fill=\"{}\" fill-opacity=\"{:.3}\"/>",
                    bx - pad_x,
                    by - pad_y,
                    bw + pad_x * 2.0,
                    bh + pad_y * 2.0,
                    HexColor(bg),
                    f32::from(bg[3]) / 255.0,
                );
            }
            write_text_svg_elements_styled(
                out, *position, content, *font_size, family, *color, *outline,
            );
        }
        RasterOp::Mosaic { .. }
        | RasterOp::GaussianBlur { .. }
        | RasterOp::SolidFill { .. }
        | RasterOp::Spotlight { .. } => {}
    }
}
