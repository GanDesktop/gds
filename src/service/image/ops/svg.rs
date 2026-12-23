//! Direct `tiny_skia` overlay batching, spotlight masks, and `resvg` text compositing onto RGBA8.

use image::RgbaImage;
use resvg::{tiny_skia, usvg};

use crate::service::svg::{svg_hex, write_text_svg_elements_styled};

use super::{
    super::{Error, PixelRect, system_fonts},
    RasterOp, SpotlightShape,
    redact::{apply_solid_fill, blend_premultiplied_multiply, blend_premultiplied_over},
    shapes,
    transform::MAX_RESIZE_RGBA_BYTES,
    vector::{
        clamp_f32_bounds, clip_target, finite_slice, intersect_rect, measure_text_bounds_in_family,
        normalize_rect, op_dirty_bounds, union_rect,
    },
};

const MAX_SPOTLIGHT_MASK_BYTES: u64 = MAX_RESIZE_RGBA_BYTES / 4;

fn new_pixmap(rect: PixelRect) -> Result<tiny_skia::Pixmap, Error> {
    tiny_skia::Pixmap::new(rect.width, rect.height).ok_or(Error::TooLarge {
        limit_bytes: u64::from(u32::MAX),
        actual_bytes: u64::from(rect.width)
            .saturating_mul(u64::from(rect.height))
            .saturating_mul(4),
    })
}

fn render_svg_text_into_pixmap(
    svg_body: &str,
    render_rect: PixelRect,
    pixmap: &mut tiny_skia::Pixmap,
) -> Result<(), Error> {
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"{} {} {} {}\">{svg_body}</svg>",
        render_rect.width,
        render_rect.height,
        render_rect.x,
        render_rect.y,
        render_rect.width,
        render_rect.height
    );
    let options = usvg::Options {
        fontdb: system_fonts(),
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_data(svg.as_bytes(), &options)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    Ok(())
}

fn blit_pixmap_clipped(
    canvas: &mut RgbaImage,
    pixmap: &tiny_skia::Pixmap,
    render_rect: PixelRect,
    blit_rect: PixelRect,
    mut blend: impl FnMut(&mut [u8], tiny_skia::PremultipliedColorU8),
) {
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
        for (col, &src) in src_row.iter().enumerate() {
            let off = dst_row_start + col * 4;
            blend(&mut dst[off..off + 4], src);
        }
    }
}

pub(super) fn apply_multiply_polyline(
    canvas: &mut RgbaImage,
    op: &RasterOp,
    clip_rect: Option<PixelRect>,
) -> Result<(), Error> {
    let RasterOp::Polyline {
        points,
        color,
        stroke_width,
        opacity,
        ..
    } = op
    else {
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
    let mut pixmap = new_pixmap(render_rect)?;
    let transform =
        tiny_skia::Transform::from_translate(-(render_rect.x as f32), -(render_rect.y as f32));
    if !shapes::draw_polyline(
        &mut pixmap,
        points,
        *color,
        *stroke_width,
        *opacity,
        transform,
    ) {
        return Ok(());
    }
    blit_pixmap_clipped(canvas, &pixmap, render_rect, blit_rect, |dst, src| {
        let sa = src.alpha();
        if sa != 0 {
            blend_premultiplied_multiply(
                dst,
                f32::from(src.red()),
                f32::from(src.green()),
                f32::from(src.blue()),
                f32::from(sa),
            );
        }
    });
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

fn rasterize_spotlight_cutout(cutout: &SpotlightCutout) -> Result<tiny_skia::Pixmap, Error> {
    let mut pixmap = new_pixmap(cutout.cutout_box)?;
    let transform = tiny_skia::Transform::from_translate(
        -(cutout.cutout_box.x as f32),
        -(cutout.cutout_box.y as f32),
    );
    let path = match cutout.shape {
        SpotlightShape::Rect => shapes::build_rounded_rect_path(
            cutout.nx,
            cutout.ny,
            cutout.nw,
            cutout.nh,
            cutout.corner_radius,
        ),
        SpotlightShape::Ellipse => {
            let cx = cutout.nx + cutout.nw * 0.5;
            let cy = cutout.ny + cutout.nh * 0.5;
            let rx = (cutout.nw * 0.5).max(0.5);
            let ry = (cutout.nh * 0.5).max(0.5);
            shapes::build_ellipse_path(cx, cy, rx, ry)
        }
    };
    if let Some(path) = path {
        pixmap.fill_path(
            &path,
            &shapes::solid_paint([255, 255, 255, 255]),
            tiny_skia::FillRule::Winding,
            transform,
            None,
        );
    }
    Ok(pixmap)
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
        let pixmap = rasterize_spotlight_cutout(cutout)?;
        blit_pixmap_clipped(canvas, &pixmap, cutout.cutout_box, inner, |dst, src| {
            blend_spotlight_pixel(dst, dim_color, src.alpha());
        });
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
        let pixmap = rasterize_spotlight_cutout(cutout)?;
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

pub(super) fn flush_vector_overlay(
    canvas: &mut RgbaImage,
    pending_ops: &mut Vec<&RasterOp>,
    dirty_bounds: &mut Option<PixelRect>,
    clip_rect: Option<PixelRect>,
) -> Result<(), Error> {
    let Some(render_rect) = dirty_bounds.take() else {
        pending_ops.clear();
        return Ok(());
    };
    let Some(blit_rect) = clip_target(render_rect, clip_rect) else {
        pending_ops.clear();
        return Ok(());
    };
    if pending_ops.is_empty() {
        return Ok(());
    }

    // Rasterize the unclipped union of intersecting ops (`render_rect`) before slicing `blit_rect`:
    // clipping the pixmap to `blit_rect` alters `tiny-skia` edge clipping and `resvg`'s
    // `max_bbox`, causing subpixel anti-aliasing seams on sliced curves/strokes/glyphs.
    let mut pixmap = new_pixmap(render_rect)?;
    let transform =
        tiny_skia::Transform::from_translate(-(render_rect.x as f32), -(render_rect.y as f32));
    for op in pending_ops.drain(..) {
        render_vector_op(&mut pixmap, op, render_rect, transform)?;
    }

    // Blend premultiplied dirty-region overlay pixmap over Straight RGBA8 destination canvas.
    blit_pixmap_clipped(canvas, &pixmap, render_rect, blit_rect, |dst, src| {
        let sa = src.alpha();
        if sa == 0 {
            return;
        }
        if sa == 255 {
            dst.copy_from_slice(&[src.red(), src.green(), src.blue(), 255]);
        } else {
            blend_premultiplied_over(
                dst,
                f32::from(src.red()),
                f32::from(src.green()),
                f32::from(src.blue()),
                f32::from(sa),
            );
        }
    });
    Ok(())
}

fn render_vector_op(
    pixmap: &mut tiny_skia::Pixmap,
    op: &RasterOp,
    render_rect: PixelRect,
    transform: tiny_skia::Transform,
) -> Result<(), Error> {
    match op {
        RasterOp::Line { .. }
        | RasterOp::Arrow { .. }
        | RasterOp::Rect { .. }
        | RasterOp::Ellipse { .. }
        | RasterOp::Polyline { .. } => {
            shapes::draw_geometry_op(pixmap, op, transform);
        }
        RasterOp::StepBadge {
            center,
            number,
            radius,
            text_color,
            ..
        } => {
            if !finite_slice(&[center[0], center[1], *radius]) {
                return Ok(());
            }
            shapes::draw_geometry_op(pixmap, op, transform);
            if text_color[3] > 0 {
                let r = radius.max(8.0);
                let digits = (number.checked_ilog10().unwrap_or(0) + 1) as f32;
                let font_size = (r * 1.1).min(r * 2.6 / digits);
                let text_svg = format!(
                    "<text x=\"{}\" y=\"{}\" text-anchor=\"middle\" dominant-baseline=\"central\" font-size=\"{font_size}\" font-weight=\"700\" font-family=\"sans-serif\" fill=\"{}\" fill-opacity=\"{:.3}\">{number}</text>",
                    center[0],
                    center[1],
                    svg_hex(*text_color),
                    f32::from(text_color[3]) / 255.0
                );
                render_svg_text_into_pixmap(&text_svg, render_rect, pixmap)?;
            }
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
                shapes::fill_rounded_rect(
                    pixmap,
                    [bx - pad_x, by - pad_y, bw + pad_x * 2.0, bh + pad_y * 2.0],
                    rx,
                    bg,
                    transform,
                );
            }
            let mut text_svg = String::new();
            write_text_svg_elements_styled(
                &mut text_svg,
                *position,
                content,
                *font_size,
                family,
                *color,
                *outline,
            );
            if !text_svg.is_empty() {
                render_svg_text_into_pixmap(&text_svg, render_rect, pixmap)?;
            }
        }
        RasterOp::Mosaic { .. }
        | RasterOp::GaussianBlur { .. }
        | RasterOp::SolidFill { .. }
        | RasterOp::Spotlight { .. } => {}
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn append_svg_op(out: &mut String, op: &RasterOp) {
    if let RasterOp::Line { stroke_style, .. } | RasterOp::Arrow { stroke_style, .. } = op {
        let cap_attr = match shapes::open_stroke_line_cap(*stroke_style) {
            tiny_skia::LineCap::Butt => "stroke-linecap=\"butt\"",
            tiny_skia::LineCap::Round => "stroke-linecap=\"round\"",
            tiny_skia::LineCap::Square => "stroke-linecap=\"square\"",
        };
        out.push_str(cap_attr);
    }
}
