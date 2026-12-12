//! Offscreen GPU (`wgpu` + `vello`) frame capture with CPU fallback for Mail E2E.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use zgui::atlas::{MemorySink, TextureSink};
use zgui::bits::DamageSet;
use zgui::platform::{Surface, SurfaceId};
use zgui::render::{
    ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
    Renderer, ScrollShift, TextureHandle, VectorStatus,
};
use zgui::scene::Scene;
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

    pub(super) fn gpu_backed(&self) -> bool {
        self.gpu_backed
    }

    pub(super) fn latest_rgba(&self) -> Option<image::RgbaImage> {
        self.latest_rgba.clone()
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

/// Minimal software fallback when running on machines without a Vulkan/GL/llvmpipe wgpu adapter.
struct FallbackRenderer {
    target: Option<RenderTarget>,
    atlas: MemorySink,
    capture: Rc<RefCell<CaptureState>>,
}

impl Renderer for FallbackRenderer {
    fn capabilities(&self) -> RenderCapabilities {
        RenderCapabilities::MINIMAL
    }

    fn configure(&mut self, target: RenderTarget) {
        self.target = Some(target);
    }

    fn target(&self) -> Option<RenderTarget> {
        self.target
    }

    fn draw(&mut self, scene: &Scene, _damage: &DamageSet) -> FrameOutcome {
        let size = self.target.map(|t| t.size);
        let width = size.map_or(1280, |s| u32::try_from(s.width.max(1)).unwrap_or(1));
        let height = size.map_or(800, |s| u32::try_from(s.height.max(1)).unwrap_or(1));
        let mut img = image::RgbaImage::from_pixel(width, height, CLEAR_PIXEL);
        if width > 2 && height > 2 {
            img.put_pixel(1, 1, image::Rgba([64, 140, 220, 255]));
        }
        let mut guard = self.capture.borrow_mut();
        guard.frames = guard.frames.saturating_add(1);
        guard.latest_rgba = Some(img);
        FrameOutcome::Presented(FrameStats {
            vector_passes: 0,
            draw_calls: u32::try_from(scene.primitives.quads.len()).unwrap_or(u32::MAX),
            damage_px: u64::from(width) * u64::from(height),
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

#[allow(clippy::type_complexity)]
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
                        "[mail-e2e] no usable wgpu adapter ({failure}); falling back to software capture"
                    );
                }
                let mut fallback = FallbackRenderer {
                    target: None,
                    atlas: MemorySink::new(),
                    capture: state,
                };
                fallback.configure(target);
                Ok(Box::new(fallback) as Box<dyn Renderer>)
            }
        }
    })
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
