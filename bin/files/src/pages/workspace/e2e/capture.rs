//! Offscreen GPU/CPU frame capture and snapshot persistence for headless Files E2E runs.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use zgui::atlas::{MemorySink, TextureId, TextureKind, TextureSink};
use zgui::bits::DamageSet;
use zgui::geom::{DevicePx, Matrix4, Point, Rect, Size, transformed_bounds};
use zgui::platform::{Surface, SurfaceId};
use zgui::render::{
    ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
    Renderer, ScrollShift, TextureHandle, VectorStatus,
};
use zgui::scene::{ClipId, ColorSprite, Paint, PaintId, PaintKind, Placements, Scene};
use zgui_render_wgpu::{Pixels, SharedGraphics, WgpuRenderer, wgpu};

use super::a11y::SemanticStore;

const CLEAR_PIXEL: image::Rgba<u8> = image::Rgba([24, 24, 28, 255]);

#[derive(Default)]
pub(super) struct CaptureState {
    latest_rgba: Option<image::RgbaImage>,
    frames: u64,
    gpu_backed: bool,
}

impl CaptureState {
    pub(super) fn frames(&self) -> u64 {
        self.frames
    }

    pub(super) fn backend_label(&self) -> &'static str {
        if self.gpu_backed {
            "wgpu+vello"
        } else {
            "cpu-fallback"
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct CaptureRegistry {
    primary: Rc<RefCell<CaptureState>>,
    by_surface: Rc<RefCell<HashMap<SurfaceId, Rc<RefCell<CaptureState>>>>>,
    warned_fallback: Rc<Cell<bool>>,
}

impl CaptureRegistry {
    pub(super) fn primary(&self) -> &Rc<RefCell<CaptureState>> {
        &self.primary
    }

    pub(super) fn state_for(&self, id: SurfaceId) -> Rc<RefCell<CaptureState>> {
        let mut map = self.by_surface.borrow_mut();
        if let Some(existing) = map.get(&id) {
            return Rc::clone(existing);
        }
        let state = if map.is_empty() {
            Rc::clone(&self.primary)
        } else {
            Rc::new(RefCell::new(CaptureState::default()))
        };
        map.insert(id, Rc::clone(&state));
        state
    }
}

fn pixels_to_rgba(pixels: &Pixels) -> image::RgbaImage {
    let size = pixels.size();
    let width = u32::try_from(size.width.max(1)).unwrap_or(1);
    let height = u32::try_from(size.height.max(1)).unwrap_or(1);
    let raw = pixels.bytes();
    let mut rgba = Vec::with_capacity(raw.len());
    let [bg_r, bg_g, bg_b, _] = CLEAR_PIXEL.0;
    // `WgpuRenderer` composites into a premultiplied offscreen target; blend over the
    // headless desktop backdrop (`CLEAR_PIXEL`) so PNG captures store unpremultiplied
    // opaque RGBA matching a Wayland compositor screenshot.
    let blend = |r: u8, g: u8, b: u8, a: u8| -> [u8; 4] {
        if a == 255 {
            [r, g, b, 255]
        } else {
            let inv = u16::from(255 - a);
            [
                (u16::from(r) + (u16::from(bg_r) * inv + 127) / 255).min(255) as u8,
                (u16::from(g) + (u16::from(bg_g) * inv + 127) / 255).min(255) as u8,
                (u16::from(b) + (u16::from(bg_b) * inv + 127) / 255).min(255) as u8,
                255,
            ]
        }
    };
    if pixels.is_bgra() {
        for &[b, g, r, a] in raw.as_chunks::<4>().0 {
            rgba.extend_from_slice(&blend(r, g, b, a));
        }
    } else {
        for &[r, g, b, a] in raw.as_chunks::<4>().0 {
            rgba.extend_from_slice(&blend(r, g, b, a));
        }
    }
    image::RgbaImage::from_raw(width, height, rgba)
        .unwrap_or_else(|| image::RgbaImage::from_pixel(width, height, CLEAR_PIXEL))
}

struct GpuCaptureRenderer {
    renderer: WgpuRenderer,
    capture: Rc<RefCell<CaptureState>>,
}

impl Renderer for GpuCaptureRenderer {
    fn capabilities(&self) -> RenderCapabilities {
        self.renderer.capabilities()
    }

    fn configure(&mut self, target: RenderTarget) {
        self.renderer.configure(target);
    }

    fn composed_survives_configure(&self) -> bool {
        self.renderer.composed_survives_configure()
    }

    fn shifts_composed_pixels(&self) -> bool {
        self.renderer.shifts_composed_pixels()
    }

    fn shift_composed(&mut self, shift: ScrollShift) {
        self.renderer.shift_composed(shift);
    }

    fn target(&self) -> Option<RenderTarget> {
        self.renderer.target()
    }

    fn vector_status(&self) -> VectorStatus {
        self.renderer.vector_status()
    }

    fn draw(&mut self, scene: &Scene, damage: &DamageSet) -> FrameOutcome {
        let outcome = self.renderer.draw(scene, damage);
        let mut guard = self.capture.borrow_mut();
        guard.frames = guard.frames.saturating_add(1);
        if matches!(outcome, FrameOutcome::Presented(_)) || guard.latest_rgba.is_none() {
            let pixels = self
                .renderer
                .read_presented()
                .unwrap_or_else(|| self.renderer.read_composed());
            guard.latest_rgba = Some(pixels_to_rgba(&pixels));
        }
        outcome
    }

    fn register_external(&mut self, texture: ExternalTexture) -> TextureHandle {
        self.renderer.register_external(texture)
    }

    fn release_external(&mut self, handle: TextureHandle) {
        self.renderer.release_external(handle);
    }

    fn memory(&self) -> MemoryReport {
        self.renderer.memory()
    }

    fn texture_sink(&mut self) -> &mut dyn TextureSink {
        self.renderer.texture_sink()
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn core::any::Any> {
        self.renderer.as_any_mut()
    }

    fn as_any(&self) -> Option<&dyn core::any::Any> {
        self.renderer.as_any()
    }
}

pub(super) fn renderer_factory(
    registry: CaptureRegistry,
) -> Box<
    dyn FnMut(
        &Arc<dyn Surface>,
        RenderTarget,
    ) -> std::result::Result<Box<dyn Renderer>, zgui::Error>,
> {
    let graphics = SharedGraphics::new();
    Box::new(move |surface, target| {
        let state = registry.state_for(surface.id());
        match graphics.renderer_offscreen(target, wgpu::TextureFormat::Bgra8Unorm, false) {
            Ok(mut renderer) => {
                zgui_render_vector_vello::attach(&mut renderer, target.size);
                state.borrow_mut().gpu_backed = true;
                Ok(Box::new(GpuCaptureRenderer {
                    renderer,
                    capture: state,
                }) as Box<dyn Renderer>)
            }
            Err(failure) => {
                if !registry.warned_fallback.replace(true) {
                    eprintln!(
                        "Files E2E: no usable wgpu adapter ({failure}); falling back to CPU CaptureRenderer"
                    );
                }
                let mut fallback = CaptureRenderer::with_state(state);
                fallback.configure(target);
                Ok(Box::new(fallback) as Box<dyn Renderer>)
            }
        }
    })
}

#[derive(Default)]
struct CaptureRenderer {
    target: Option<RenderTarget>,
    atlas: MemorySink,
    canvas: Option<image::RgbaImage>,
    capture: Rc<RefCell<CaptureState>>,
}

impl CaptureRenderer {
    fn with_state(capture: Rc<RefCell<CaptureState>>) -> Self {
        Self {
            target: None,
            atlas: MemorySink::new(),
            canvas: None,
            capture,
        }
    }
}

struct DamageRegion {
    full: bool,
    rects: Vec<[i32; 4]>,
    bbox: [i32; 4],
}

impl DamageRegion {
    fn full(max_w: i32, max_h: i32) -> Self {
        let bbox = [0, 0, max_w, max_h];
        Self {
            full: true,
            rects: vec![bbox],
            bbox,
        }
    }

    fn from_rects(rects: Vec<[i32; 4]>) -> Option<Self> {
        if rects.is_empty() {
            return None;
        }
        let mut bbox = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
        for &[x0, y0, x1, y1] in &rects {
            bbox[0] = bbox[0].min(x0);
            bbox[1] = bbox[1].min(y0);
            bbox[2] = bbox[2].max(x1);
            bbox[3] = bbox[3].max(y1);
        }
        Some(Self {
            full: false,
            rects,
            bbox,
        })
    }

    fn contains(&self, x: i32, y: i32) -> bool {
        self.full
            || self.rects.len() == 1
            || self
                .rects
                .iter()
                .any(|&[x0, y0, x1, y1]| x >= x0 && x < x1 && y >= y0 && y < y1)
    }

    fn clipped_span(&self, bounds: [f32; 4], clip: [i32; 4]) -> Option<[i32; 4]> {
        if bounds[2] <= 0.0 || bounds[3] <= 0.0 {
            return None;
        }
        let x0 = (bounds[0].floor() as i32).max(clip[0]).max(self.bbox[0]);
        let y0 = (bounds[1].floor() as i32).max(clip[1]).max(self.bbox[1]);
        let x1 = ((bounds[0] + bounds[2]).ceil() as i32)
            .min(clip[2])
            .min(self.bbox[2]);
        let y1 = ((bounds[1] + bounds[3]).ceil() as i32)
            .min(clip[3])
            .min(self.bbox[3]);
        (x0 < x1 && y0 < y1).then_some([x0, y0, x1, y1])
    }
}

fn blend_premultiplied(dst: &mut [u8; 4], src: [f32; 4]) {
    let sa = src[3].clamp(0.0, 1.0);
    if sa <= 0.0 {
        return;
    }
    let inv = 1.0 - sa;
    let out_r = (src[0].clamp(0.0, 1.0) * 255.0 + f32::from(dst[0]) * inv).round();
    let out_g = (src[1].clamp(0.0, 1.0) * 255.0 + f32::from(dst[1]) * inv).round();
    let out_b = (src[2].clamp(0.0, 1.0) * 255.0 + f32::from(dst[2]) * inv).round();
    let out_a = (sa * 255.0 + f32::from(dst[3]) * inv).round();
    dst[0] = out_r.clamp(0.0, 255.0) as u8;
    dst[1] = out_g.clamp(0.0, 255.0) as u8;
    dst[2] = out_b.clamp(0.0, 255.0) as u8;
    dst[3] = out_a.clamp(0.0, 255.0) as u8;
}

fn fill_rect(
    img: &mut image::RgbaImage,
    bounds: [f32; 4],
    clip: [i32; 4],
    damage: &DamageRegion,
    color: [f32; 4],
) {
    if color[3] <= 0.0 {
        return;
    }
    let Some([x0, y0, x1, y1]) = damage.clipped_span(bounds, clip) else {
        return;
    };
    for y in y0..y1 {
        for x in x0..x1 {
            if !damage.contains(x, y) {
                continue;
            }
            let px = img.get_pixel_mut(x as u32, y as u32);
            blend_premultiplied(&mut px.0, color);
        }
    }
}

fn place_bounds(matrices: &[Matrix4], slot: u32, bounds: [f32; 4]) -> [f32; 4] {
    if bounds[2] <= 0.0 || bounds[3] <= 0.0 {
        return [0.0; 4];
    }
    let Some(matrix) = matrices.get(slot as usize) else {
        return bounds;
    };
    let rect = Rect::new(
        Point::new(DevicePx(bounds[0]), DevicePx(bounds[1])),
        Size::new(DevicePx(bounds[2]), DevicePx(bounds[3])),
    );
    let placed = transformed_bounds(matrix, rect);
    [
        placed.origin.x.0,
        placed.origin.y.0,
        placed.size.width.0,
        placed.size.height.0,
    ]
}

fn resolve_clip_rect(
    scene: &Scene,
    placements: &Placements,
    clip: u32,
    max_w: i32,
    max_h: i32,
) -> [i32; 4] {
    let resolved = scene
        .clips
        .resolve_placed(ClipId(clip), &|space| placements.get(space).copied());
    let cx0 = f64::from(resolved.aabb[0])
        .floor()
        .clamp(0.0, f64::from(max_w)) as i32;
    let cy0 = f64::from(resolved.aabb[1])
        .floor()
        .clamp(0.0, f64::from(max_h)) as i32;
    let cx1 = (f64::from(resolved.aabb[0]) + f64::from(resolved.aabb[2]))
        .ceil()
        .clamp(0.0, f64::from(max_w)) as i32;
    let cy1 = (f64::from(resolved.aabb[1]) + f64::from(resolved.aabb[3]))
        .ceil()
        .clamp(0.0, f64::from(max_h)) as i32;
    [cx0, cy0, cx1, cy1]
}

fn intersect_clip(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

fn texture_id_from_word(word: u32) -> Option<TextureId> {
    let kind = match word >> 16 {
        0 => TextureKind::Mono,
        1 => TextureKind::Subpixel,
        2 => TextureKind::Color,
        3 => TextureKind::Image,
        _ => return None,
    };
    Some(TextureId::new(kind, word & 0xffff))
}

fn paint_color(scene: &Scene, kind: u32, index: u32) -> Option<[f32; 4]> {
    if kind == PaintKind::None as u32 {
        return None;
    }
    match scene.paints.get(PaintId(index)) {
        Some(Paint::Solid(color)) => Some(color.to_premultiplied_srgb()),
        Some(Paint::Gradient { stops, .. }) => {
            stops.first().map(|stop| stop.color.to_premultiplied_srgb())
        }
        _ => None,
    }
}

impl Renderer for CaptureRenderer {
    fn capabilities(&self) -> RenderCapabilities {
        RenderCapabilities::MINIMAL
    }

    fn configure(&mut self, target: RenderTarget) {
        self.target = Some(target);
    }

    fn target(&self) -> Option<RenderTarget> {
        self.target
    }

    fn draw(&mut self, scene: &Scene, damage: &DamageSet) -> FrameOutcome {
        let size = self
            .target
            .map(|target| target.size)
            .unwrap_or_else(|| scene.viewport());
        let width = u32::try_from(size.width.max(1)).unwrap_or(1);
        let height = u32::try_from(size.height.max(1)).unwrap_or(1);
        let max_w = i32::try_from(width).unwrap_or(i32::MAX);
        let max_h = i32::try_from(height).unwrap_or(i32::MAX);

        let resized = self
            .canvas
            .as_ref()
            .is_none_or(|canvas| canvas.width() != width || canvas.height() != height);
        if resized {
            self.canvas = Some(image::RgbaImage::from_pixel(width, height, CLEAR_PIXEL));
        }
        let img = self
            .canvas
            .get_or_insert_with(|| image::RgbaImage::from_pixel(width, height, CLEAR_PIXEL));

        let full_clear = resized || damage.is_full();
        let region = if full_clear {
            for px in img.pixels_mut() {
                *px = CLEAR_PIXEL;
            }
            DamageRegion::full(max_w, max_h)
        } else if damage.is_empty() {
            let mut guard = self.capture.borrow_mut();
            guard.latest_rgba = Some(img.clone());
            guard.frames = guard.frames.saturating_add(1);
            return FrameOutcome::Presented(FrameStats {
                vector_passes: 0,
                draw_calls: 0,
                damage_px: 0,
                bytes_uploaded: 0,
                memory: MemoryReport::ZERO,
            });
        } else {
            let rects: Vec<[i32; 4]> = damage
                .rects()
                .iter()
                .filter_map(|r| {
                    let x0 = r.origin.x.clamp(0, max_w);
                    let y0 = r.origin.y.clamp(0, max_h);
                    let x1 = r.origin.x.saturating_add(r.size.width).clamp(0, max_w);
                    let y1 = r.origin.y.saturating_add(r.size.height).clamp(0, max_h);
                    (x0 < x1 && y0 < y1).then_some([x0, y0, x1, y1])
                })
                .collect();
            let Some(region) = DamageRegion::from_rects(rects) else {
                let mut guard = self.capture.borrow_mut();
                guard.latest_rgba = Some(img.clone());
                guard.frames = guard.frames.saturating_add(1);
                return FrameOutcome::Presented(FrameStats {
                    vector_passes: 0,
                    draw_calls: 0,
                    damage_px: 0,
                    bytes_uploaded: 0,
                    memory: MemoryReport::ZERO,
                });
            };
            for &[x0, y0, x1, y1] in &region.rects {
                for py in y0..y1 {
                    for px in x0..x1 {
                        img.put_pixel(px as u32, py as u32, CLEAR_PIXEL);
                    }
                }
            }
            region
        };

        let placements = scene.placements();
        let matrices: Vec<Matrix4> = placements.matrices().collect();

        #[derive(Clone, Copy)]
        enum DrawItem {
            Quad(usize, u32),
            Mono(usize, u32),
            Color(usize, u32),
        }

        let mut items = Vec::with_capacity(
            scene.primitives.quads.len()
                + scene.primitives.mono_sprites.len()
                + scene.primitives.color_sprites.len(),
        );
        for (idx, quad) in scene.primitives.quads.iter().enumerate() {
            items.push(DrawItem::Quad(idx, quad.order));
        }
        for (idx, sprite) in scene.primitives.mono_sprites.iter().enumerate() {
            items.push(DrawItem::Mono(idx, sprite.order));
        }
        for (idx, sprite) in scene.primitives.color_sprites.iter().enumerate() {
            items.push(DrawItem::Color(idx, sprite.order));
        }
        items.sort_by_key(|item| match *item {
            DrawItem::Quad(idx, order) => (order, 0_u8, idx),
            DrawItem::Color(idx, order) => (order, 1_u8, idx),
            DrawItem::Mono(idx, order) => (order, 2_u8, idx),
        });

        for item in items {
            match item {
                DrawItem::Quad(idx, _) => {
                    let quad = &scene.primitives.quads[idx];
                    let placed = place_bounds(&matrices, quad.transform, quad.bounds);
                    let clip = resolve_clip_rect(scene, &placements, quad.clip, max_w, max_h);
                    if let Some(fill) = paint_color(scene, quad.fill.kind, quad.fill.index) {
                        fill_rect(img, placed, clip, &region, fill);
                    }
                    if let Some(stroke) = paint_color(scene, quad.stroke.kind, quad.stroke.index) {
                        let [x, y, w, h] = placed;
                        let [t, r, b, l] = quad.border;
                        if t > 0.0 {
                            fill_rect(img, [x, y, w, t], clip, &region, stroke);
                        }
                        if b > 0.0 {
                            fill_rect(img, [x, y + h - b, w, b], clip, &region, stroke);
                        }
                        if l > 0.0 {
                            fill_rect(img, [x, y, l, h], clip, &region, stroke);
                        }
                        if r > 0.0 {
                            fill_rect(img, [x + w - r, y, r, h], clip, &region, stroke);
                        }
                    }
                }
                DrawItem::Mono(idx, _) => {
                    let sprite = &scene.primitives.mono_sprites[idx];
                    if sprite.tile.is_unresolved() {
                        continue;
                    }
                    let Some(tex_id) = texture_id_from_word(sprite.tile.texture) else {
                        continue;
                    };
                    let [tx, ty, tw, th] = sprite.tile.bounds;
                    let placed = place_bounds(&matrices, sprite.transform, sprite.bounds);
                    let [dx, dy, dw, dh] = placed;
                    if tw <= 0 || th <= 0 || dw <= 0.0 || dh <= 0.0 {
                        continue;
                    }
                    let clip = resolve_clip_rect(scene, &placements, sprite.clip, max_w, max_h);
                    let Some([start_x, start_y, end_x, end_y]) = region.clipped_span(placed, clip)
                    else {
                        continue;
                    };
                    for py in start_y..end_y {
                        let v = ((py as f32 + 0.5 - dy) / dh) * th as f32;
                        let sy = ty + (v.floor() as i32).clamp(0, th - 1);
                        for px in start_x..end_x {
                            if !region.contains(px, py) {
                                continue;
                            }
                            let u = ((px as f32 + 0.5 - dx) / dw) * tw as f32;
                            let sx = tx + (u.floor() as i32).clamp(0, tw - 1);
                            if let Some(cov_bytes) = self.atlas.texel(tex_id, sx, sy)
                                && let Some(&cov_u8) = cov_bytes.first()
                                && cov_u8 > 0
                            {
                                let cov = f32::from(cov_u8) / 255.0;
                                let tinted = [
                                    sprite.color[0] * cov,
                                    sprite.color[1] * cov,
                                    sprite.color[2] * cov,
                                    sprite.color[3] * cov,
                                ];
                                let px_dst = img.get_pixel_mut(px as u32, py as u32);
                                blend_premultiplied(&mut px_dst.0, tinted);
                            }
                        }
                    }
                }
                DrawItem::Color(idx, _) => {
                    let sprite = &scene.primitives.color_sprites[idx];
                    if sprite.tile.is_unresolved() {
                        continue;
                    }
                    let Some(tex_id) = texture_id_from_word(sprite.tile.texture) else {
                        continue;
                    };
                    let [tx, ty, tw, th] = sprite.tile.bounds;
                    let placed = place_bounds(&matrices, sprite.transform, sprite.bounds);
                    let [dx, dy, dw, dh] = placed;
                    let opacity = sprite.opacity.clamp(0.0, 1.0);
                    if tw <= 0 || th <= 0 || dw <= 0.0 || dh <= 0.0 || opacity <= 0.0 {
                        continue;
                    }
                    let frame = place_bounds(&matrices, sprite.transform, sprite.frame);
                    let frame_clip = [
                        frame[0].floor().clamp(0.0, max_w as f32) as i32,
                        frame[1].floor().clamp(0.0, max_h as f32) as i32,
                        (frame[0] + frame[2]).ceil().clamp(0.0, max_w as f32) as i32,
                        (frame[1] + frame[3]).ceil().clamp(0.0, max_h as f32) as i32,
                    ];
                    let scene_clip =
                        resolve_clip_rect(scene, &placements, sprite.clip, max_w, max_h);
                    let clip = intersect_clip(scene_clip, frame_clip);
                    let Some([start_x, start_y, end_x, end_y]) = region.clipped_span(placed, clip)
                    else {
                        continue;
                    };
                    let grayscale = (sprite.flags & ColorSprite::GRAYSCALE) != 0;
                    for py in start_y..end_y {
                        let v = ((py as f32 + 0.5 - dy) / dh) * th as f32;
                        let sy = ty + (v.floor() as i32).clamp(0, th - 1);
                        for px in start_x..end_x {
                            if !region.contains(px, py) {
                                continue;
                            }
                            let u = ((px as f32 + 0.5 - dx) / dw) * tw as f32;
                            let sx = tx + (u.floor() as i32).clamp(0, tw - 1);
                            if let Some(texel) = self.atlas.texel(tex_id, sx, sy)
                                && texel.len() >= 4
                                && texel[3] > 0
                            {
                                let mut r = (f32::from(texel[0]) / 255.0) * opacity;
                                let mut g = (f32::from(texel[1]) / 255.0) * opacity;
                                let mut b = (f32::from(texel[2]) / 255.0) * opacity;
                                let a = (f32::from(texel[3]) / 255.0) * opacity;
                                if grayscale {
                                    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                                    r = lum;
                                    g = lum;
                                    b = lum;
                                }
                                let px_dst = img.get_pixel_mut(px as u32, py as u32);
                                blend_premultiplied(&mut px_dst.0, [r, g, b, a]);
                            }
                        }
                    }
                }
            }
        }

        {
            let mut guard = self.capture.borrow_mut();
            guard.latest_rgba = Some(img.clone());
            guard.frames = guard.frames.saturating_add(1);
        }

        let damage_px = if full_clear {
            u64::from(width) * u64::from(height)
        } else {
            region
                .rects
                .iter()
                .map(|&[x0, y0, x1, y1]| {
                    u64::try_from((x1 - x0).max(0)).unwrap_or(0)
                        * u64::try_from((y1 - y0).max(0)).unwrap_or(0)
                })
                .sum()
        };

        FrameOutcome::Presented(FrameStats {
            vector_passes: 0,
            draw_calls: u32::try_from(
                scene.primitives.quads.len()
                    + scene.primitives.mono_sprites.len()
                    + scene.primitives.color_sprites.len(),
            )
            .unwrap_or(u32::MAX),
            damage_px,
            bytes_uploaded: 0,
            memory: MemoryReport::ZERO,
        })
    }

    fn register_external(&mut self, _texture: ExternalTexture) -> TextureHandle {
        TextureHandle(0)
    }

    fn release_external(&mut self, _handle: TextureHandle) {}

    fn memory(&self) -> MemoryReport {
        MemoryReport::ZERO
    }

    fn texture_sink(&mut self) -> &mut dyn TextureSink {
        &mut self.atlas
    }
}

pub(super) fn write_snapshot_files(
    name: &str,
    semantic: &SemanticStore,
    capture: &Rc<RefCell<CaptureState>>,
    artifacts: &Path,
) -> Result<()> {
    let a11y_path = artifacts.join(format!("{name}.accessibility.txt"));
    fs::write(&a11y_path, semantic.dump())
        .with_context(|| format!("write accessibility dump {}", a11y_path.display()))?;
    let img = capture
        .borrow()
        .latest_rgba
        .clone()
        .with_context(|| format!("expected rendered frame before capturing {name}"))?;
    let first = *img.get_pixel(0, 0);
    ensure!(
        img.pixels().any(|px| *px != first),
        "capture {name}: rendered frame is uniform solid color"
    );
    let png_path = artifacts.join(format!("{name}.png"));
    img.save_with_format(&png_path, image::ImageFormat::Png)
        .with_context(|| format!("write screenshot {}", png_path.display()))?;
    Ok(())
}
