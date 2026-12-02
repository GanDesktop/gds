//! Halo-padded Gaussian blur, alpha-weighted mosaic pixelation, and solid-fill blending.

use image::{Rgba, RgbaImage};

use super::{super::PixelRect, vector::intersect_rect};

/// Pixelates `region` into solid `block_size`×`block_size` cells using alpha-weighted averaging.
pub fn apply_mosaic(image: &mut RgbaImage, region: PixelRect, block_size: u32) {
    apply_mosaic_clipped(image, region, block_size, None);
}

pub(super) fn apply_mosaic_clipped(
    image: &mut RgbaImage,
    region: PixelRect,
    block_size: u32,
    clip: Option<PixelRect>,
) {
    let Some(rect) = region.clamp_to(image.width(), image.height()) else {
        return;
    };
    if let Some(clip_rect) = clip
        && intersect_rect(rect, clip_rect).is_none()
    {
        return;
    }
    let step = block_size.max(2);
    let mut by = rect.y;
    while by < rect.bottom() {
        let bh = (rect.bottom() - by).min(step);
        if let Some(clip_rect) = clip
            && (by + bh <= clip_rect.y || by >= clip_rect.bottom())
        {
            by += bh;
            continue;
        }
        let mut bx = rect.x;
        while bx < rect.right() {
            let bw = (rect.right() - bx).min(step);
            let block = PixelRect::new(bx, by, bw, bh);
            let write_rect = if let Some(clip_rect) = clip {
                let Some(intersection) = intersect_rect(block, clip_rect) else {
                    bx += bw;
                    continue;
                };
                intersection
            } else {
                block
            };
            let avg = average_mosaic_block(image, block);
            fill_mosaic_block(image, write_rect, avg);
            bx += bw;
        }
        by += bh;
    }
}

fn average_mosaic_block(image: &RgbaImage, block: PixelRect) -> Rgba<u8> {
    let mut sum_ra = 0u64;
    let mut sum_ga = 0u64;
    let mut sum_ba = 0u64;
    let mut sum_a = 0u64;
    let mut count = 0u64;
    for py in block.y..block.bottom() {
        for px in block.x..block.right() {
            let [r, g, b, a] = image.get_pixel(px, py).0;
            let a_u64 = u64::from(a);
            sum_ra += u64::from(r) * a_u64;
            sum_ga += u64::from(g) * a_u64;
            sum_ba += u64::from(b) * a_u64;
            sum_a += a_u64;
            count += 1;
        }
    }
    if sum_a == 0 || count == 0 {
        return Rgba([0, 0, 0, 0]);
    }
    let half_a = sum_a / 2;
    let avg_a = (sum_a + count / 2).checked_div(count).unwrap_or(0).min(255) as u8;
    Rgba([
        ((sum_ra + half_a) / sum_a).min(255) as u8,
        ((sum_ga + half_a) / sum_a).min(255) as u8,
        ((sum_ba + half_a) / sum_a).min(255) as u8,
        avg_a,
    ])
}

fn fill_mosaic_block(image: &mut RgbaImage, rect: PixelRect, color: Rgba<u8>) {
    for py in rect.y..rect.bottom() {
        for px in rect.x..rect.right() {
            image.put_pixel(px, py, color);
        }
    }
}

/// Blurs `region` in `O(W * H)` using a 3-pass separable sliding-window Gaussian approximation
/// on premultiplied RGBA8 pixels with halo padding to avoid dark border bleed.
pub fn apply_gaussian_blur(image: &mut RgbaImage, region: PixelRect, radius: u32) {
    if let Some(blur) = BlurredRegion::compute(image, region, radius) {
        blur.write(image);
    }
}

/// Apply the same halo-padded kernel to a separate destination, sampling only the original layer.
/// This lets interactive redactions extend across a previously blurred edge without blurring it twice.
pub fn apply_gaussian_blur_from(
    source: &RgbaImage,
    destination: &mut RgbaImage,
    region: PixelRect,
    radius: u32,
) {
    if let Some(region) = region.clamp_to(destination.width(), destination.height())
        && let Some(blur) = BlurredRegion::compute(source, region, radius)
    {
        blur.write(destination);
    }
}

struct BlurredRegion {
    rect: PixelRect,
    padded: PixelRect,
    pixels: Vec<[u16; 4]>,
}

impl BlurredRegion {
    fn compute(image: &RgbaImage, region: PixelRect, radius: u32) -> Option<Self> {
        let img_w = image.width();
        let img_h = image.height();
        let rect = region.clamp_to(img_w, img_h)?;
        let sigma = (radius.max(1) as f32).clamp(1.0, 64.0);
        let widths = kovesi_box_widths(sigma);
        let halo = (widths[0] / 2 + widths[1] / 2 + widths[2] / 2) as u32;
        let padded = rect.expand_clamped(halo, img_w, img_h)?;

        let work_w = padded.width as usize;
        let work_h = padded.height as usize;
        let pixel_count = work_w.saturating_mul(work_h);
        let mut buf_a = Vec::with_capacity(pixel_count);
        let src_stride = (img_w as usize).saturating_mul(4);
        let src_raw = image.as_raw();
        let pad_x_byte = (padded.x as usize).saturating_mul(4);
        let row_bytes = work_w.saturating_mul(4);

        for row in 0..work_h {
            let start = (padded.y as usize + row) * src_stride + pad_x_byte;
            for px in src_raw[start..start + row_bytes].as_chunks::<4>().0 {
                let a = u16::from(px[3]);
                buf_a.push([
                    u16::from(px[0]) * a,
                    u16::from(px[1]) * a,
                    u16::from(px[2]) * a,
                    a * 255,
                ]);
            }
        }

        let mut buf_b = vec![[0u16; 4]; pixel_count];
        let mut col_sums = vec![[0u32; 4]; work_w];
        for width in widths {
            if width <= 1 {
                continue;
            }
            let half = width / 2;
            box_blur_horizontal(&buf_a, &mut buf_b, work_w, work_h, half, width as u32);
            box_blur_vertical(
                &buf_b,
                &mut buf_a,
                work_w,
                work_h,
                half,
                width as u32,
                &mut col_sums,
            );
        }

        Some(Self {
            rect,
            padded,
            pixels: buf_a,
        })
    }

    fn write(self, image: &mut RgbaImage) {
        let Self {
            rect,
            padded,
            pixels: buf_a,
        } = self;
        let offset_x = (rect.x - padded.x) as usize;
        let offset_y = (rect.y - padded.y) as usize;
        let stride = image.width() as usize * 4;
        let dst_raw: &mut [u8] = image.as_mut();
        let dst_x_byte = (rect.x as usize).saturating_mul(4);
        let rect_bytes = (rect.width as usize).saturating_mul(4);

        for row in 0..rect.height as usize {
            let src_start = (offset_y + row) * padded.width as usize + offset_x;
            let dst_start = (rect.y as usize + row) * stride + dst_x_byte;
            for (dst_px, &[pm_r, pm_g, pm_b, pm_a]) in dst_raw[dst_start..dst_start + rect_bytes]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(&buf_a[src_start..src_start + rect.width as usize])
            {
                if pm_a == 0 {
                    dst_px.copy_from_slice(&[0, 0, 0, 0]);
                } else {
                    let a_denom = u32::from(pm_a);
                    let half = a_denom / 2;
                    dst_px[0] = ((u32::from(pm_r) * 255 + half) / a_denom).min(255) as u8;
                    dst_px[1] = ((u32::from(pm_g) * 255 + half) / a_denom).min(255) as u8;
                    dst_px[2] = ((u32::from(pm_b) * 255 + half) / a_denom).min(255) as u8;
                    dst_px[3] = ((a_denom + 127) / 255).min(255) as u8;
                }
            }
        }
    }
}

fn kovesi_box_widths(sigma: f32) -> [usize; 3] {
    let n = 3.0f32;
    let w_ideal = ((12.0 * sigma * sigma / n) + 1.0).sqrt();
    let mut wl = w_ideal.floor() as u32;
    if wl.is_multiple_of(2) {
        wl = wl.saturating_sub(1);
    }
    wl = wl.max(1);
    let wu = wl + 2;
    let wl_f = wl as f32;
    let m_ideal =
        (12.0 * sigma * sigma - n * wl_f * wl_f - 4.0 * n * wl_f - 3.0 * n) / (-4.0 * wl_f - 4.0);
    let m = (m_ideal.round().clamp(0.0, n)) as usize;
    let mut widths = [wu as usize; 3];
    for slot in widths.iter_mut().take(m) {
        *slot = wl as usize;
    }
    widths
}

fn box_blur_horizontal(
    src: &[[u16; 4]],
    dst: &mut [[u16; 4]],
    width: usize,
    height: usize,
    radius: usize,
    denom: u32,
) {
    let last_x = width.saturating_sub(1) as isize;
    let r = radius as isize;
    let half_denom = denom / 2;

    for row in 0..height {
        let row_start = row * width;
        let src_row = &src[row_start..row_start + width];
        let dst_row = &mut dst[row_start..row_start + width];

        let mut sum = [0u32; 4];
        for offset in -r..=r {
            let px = src_row[offset.clamp(0, last_x) as usize];
            sum[0] += u32::from(px[0]);
            sum[1] += u32::from(px[1]);
            sum[2] += u32::from(px[2]);
            sum[3] += u32::from(px[3]);
        }

        for (col, out) in dst_row.iter_mut().enumerate() {
            *out = [
                ((sum[0] + half_denom) / denom) as u16,
                ((sum[1] + half_denom) / denom) as u16,
                ((sum[2] + half_denom) / denom) as u16,
                ((sum[3] + half_denom) / denom) as u16,
            ];
            if col + 1 < width {
                let col_i = col as isize;
                let old_px = src_row[(col_i - r).clamp(0, last_x) as usize];
                let new_px = src_row[(col_i + r + 1).clamp(0, last_x) as usize];
                sum[0] = sum[0] + u32::from(new_px[0]) - u32::from(old_px[0]);
                sum[1] = sum[1] + u32::from(new_px[1]) - u32::from(old_px[1]);
                sum[2] = sum[2] + u32::from(new_px[2]) - u32::from(old_px[2]);
                sum[3] = sum[3] + u32::from(new_px[3]) - u32::from(old_px[3]);
            }
        }
    }
}

fn box_blur_vertical(
    src: &[[u16; 4]],
    dst: &mut [[u16; 4]],
    width: usize,
    height: usize,
    radius: usize,
    denom: u32,
    col_sums: &mut [[u32; 4]],
) {
    let last_y = height.saturating_sub(1) as isize;
    let r = radius as isize;
    let half_denom = denom / 2;

    col_sums.fill([0; 4]);
    for offset in -r..=r {
        let src_row = &src[(offset.clamp(0, last_y) as usize) * width..];
        for (acc, &px) in col_sums.iter_mut().zip(&src_row[..width]) {
            acc[0] += u32::from(px[0]);
            acc[1] += u32::from(px[1]);
            acc[2] += u32::from(px[2]);
            acc[3] += u32::from(px[3]);
        }
    }

    for row in 0..height {
        let dst_row = &mut dst[row * width..(row + 1) * width];
        for (out, acc) in dst_row.iter_mut().zip(col_sums.iter()) {
            *out = [
                ((acc[0] + half_denom) / denom) as u16,
                ((acc[1] + half_denom) / denom) as u16,
                ((acc[2] + half_denom) / denom) as u16,
                ((acc[3] + half_denom) / denom) as u16,
            ];
        }
        if row + 1 < height {
            let row_i = row as isize;
            let old_start = (row_i - r).clamp(0, last_y) as usize * width;
            let new_start = (row_i + r + 1).clamp(0, last_y) as usize * width;
            let old_row = &src[old_start..old_start + width];
            let new_row = &src[new_start..new_start + width];
            for ((acc, &old_px), &new_px) in col_sums.iter_mut().zip(old_row).zip(new_row) {
                acc[0] = acc[0] + u32::from(new_px[0]) - u32::from(old_px[0]);
                acc[1] = acc[1] + u32::from(new_px[1]) - u32::from(old_px[1]);
                acc[2] = acc[2] + u32::from(new_px[2]) - u32::from(old_px[2]);
                acc[3] = acc[3] + u32::from(new_px[3]) - u32::from(old_px[3]);
            }
        }
    }
}

/// Fills `region` with an opaque color or source-over alpha-blends a translucent RGBA fill.
pub fn apply_solid_fill(image: &mut RgbaImage, region: PixelRect, color: [u8; 4]) {
    let sa = color[3];
    if sa == 0 {
        return;
    }
    let img_w = image.width();
    let Some(rect) = region.clamp_to(img_w, image.height()) else {
        return;
    };
    let stride = (img_w as usize).saturating_mul(4);
    let row_start_byte = (rect.x as usize).saturating_mul(4);
    let rect_bytes = (rect.width as usize).saturating_mul(4);
    let raw: &mut [u8] = image.as_mut();

    if sa == 255 {
        for py in rect.y as usize..rect.bottom() as usize {
            let start = py * stride + row_start_byte;
            for dst_px in raw[start..start + rect_bytes].as_chunks_mut::<4>().0 {
                dst_px.copy_from_slice(&color);
            }
        }
        return;
    }

    let sa_f = f32::from(sa);
    let sa_norm = sa_f / 255.0;
    let sr_pm = f32::from(color[0]) * sa_norm;
    let sg_pm = f32::from(color[1]) * sa_norm;
    let sb_pm = f32::from(color[2]) * sa_norm;

    for py in rect.y as usize..rect.bottom() as usize {
        let start = py * stride + row_start_byte;
        for dst_px in raw[start..start + rect_bytes].as_chunks_mut::<4>().0 {
            blend_premultiplied_over(dst_px, sr_pm, sg_pm, sb_pm, sa_f);
        }
    }
}

pub(super) fn blend_premultiplied_over(
    dst: &mut [u8],
    sr_pm: f32,
    sg_pm: f32,
    sb_pm: f32,
    sa_255: f32,
) {
    let inv_sa = 255.0 - sa_255;
    let da = f32::from(dst[3]) / 255.0;
    let dr_pm = f32::from(dst[0]) * da;
    let dg_pm = f32::from(dst[1]) * da;
    let db_pm = f32::from(dst[2]) * da;

    let out_a_255 = sa_255 + da * inv_sa;
    let out_a = (out_a_255 / 255.0).max(1e-6);
    let factor = inv_sa / 255.0;

    dst[0] = ((sr_pm + dr_pm * factor) / out_a).round().clamp(0.0, 255.0) as u8;
    dst[1] = ((sg_pm + dg_pm * factor) / out_a).round().clamp(0.0, 255.0) as u8;
    dst[2] = ((sb_pm + db_pm * factor) / out_a).round().clamp(0.0, 255.0) as u8;
    dst[3] = out_a_255.round().clamp(0.0, 255.0) as u8;
}

/// Composites premultiplied source (`0..=255` scale) over straight RGBA8 `dst` using W3C Multiply.
pub(super) fn blend_premultiplied_multiply(
    dst: &mut [u8],
    sr_pm: f32,
    sg_pm: f32,
    sb_pm: f32,
    sa_255: f32,
) {
    let sa = sa_255 / 255.0;
    let sr = sr_pm / 255.0;
    let sg = sg_pm / 255.0;
    let sb = sb_pm / 255.0;

    let da = f32::from(dst[3]) / 255.0;
    let dr = (f32::from(dst[0]) / 255.0) * da;
    let dg = (f32::from(dst[1]) / 255.0) * da;
    let db = (f32::from(dst[2]) / 255.0) * da;

    let inv_sa = 1.0 - sa;
    let inv_da = 1.0 - da;
    let out_a = sa + da * inv_sa;
    let denom = out_a.max(1e-6);

    let out_r = (sr * dr + sr * inv_da + dr * inv_sa) / denom;
    let out_g = (sg * dg + sg * inv_da + dg * inv_sa) / denom;
    let out_b = (sb * db + sb * inv_da + db * inv_sa) / denom;

    dst[0] = (out_r * 255.0).round().clamp(0.0, 255.0) as u8;
    dst[1] = (out_g * 255.0).round().clamp(0.0, 255.0) as u8;
    dst[2] = (out_b * 255.0).round().clamp(0.0, 255.0) as u8;
    dst[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}
