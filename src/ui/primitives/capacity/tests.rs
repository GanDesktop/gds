use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use zgui::app::Fonts;
use zgui::geom::{DevicePx, Size};
use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
use zgui::prelude::*;
use zgui::runtime::AppError;
use zgui::vocab::Role;
use zgui_platform_headless::Harness;

use super::{
    CAPACITY_INDETERMINATE_SHADER, CAPACITY_STATIC_SHADER, CapacityBarProps, compact_percent_text,
    normalized_fraction,
};
use crate::app::Gds;
use crate::service::task_manager::Scope;

#[derive(Default)]
struct FrameObservation {
    draws: usize,
    shaded: Vec<u32>,
    vectors: usize,
}

struct RecordingSink {
    atlas: zgui::atlas::MemorySink,
    target: Option<zgui::render::RenderTarget>,
    capabilities: zgui::render::RenderCapabilities,
    observed: Rc<RefCell<FrameObservation>>,
}

impl RecordingSink {
    fn with_custom_shaders(observed: Rc<RefCell<FrameObservation>>) -> Self {
        let mut capabilities = zgui::render::RenderCapabilities::MINIMAL;
        capabilities.custom_shaders = true;
        Self {
            atlas: zgui::atlas::MemorySink::default(),
            target: None,
            capabilities,
            observed,
        }
    }
}

impl zgui::render::Renderer for RecordingSink {
    fn capabilities(&self) -> zgui::render::RenderCapabilities {
        self.capabilities
    }
    fn configure(&mut self, target: zgui::render::RenderTarget) {
        self.target = Some(target);
    }
    fn target(&self) -> Option<zgui::render::RenderTarget> {
        self.target
    }
    fn register_external(
        &mut self,
        _: zgui::render::ExternalTexture,
    ) -> zgui::render::TextureHandle {
        zgui::render::TextureHandle(0)
    }
    fn release_external(&mut self, _: zgui::render::TextureHandle) {}
    fn memory(&self) -> zgui::render::MemoryReport {
        zgui::render::MemoryReport::default()
    }
    fn draw(
        &mut self,
        scene: &zgui::scene::Scene,
        _: &zgui::bits::DamageSet,
    ) -> zgui::render::FrameOutcome {
        let mut obs = self.observed.borrow_mut();
        obs.draws += 1;
        obs.shaded = scene
            .primitives
            .shaded
            .iter()
            .map(|quad| quad.shader)
            .collect();
        obs.vectors = scene.primitives.vectors.len();
        zgui::render::FrameOutcome::Presented(zgui::render::FrameStats::default())
    }
    fn texture_sink(&mut self) -> &mut dyn zgui::atlas::TextureSink {
        &mut self.atlas
    }
}

#[test]
fn capacity_indeterminate_shaders_validate_against_wgpu_reflection() {
    assert_eq!(CAPACITY_INDETERMINATE_SHADER.validate(), Ok(()));
    assert_eq!(CAPACITY_STATIC_SHADER.validate(), Ok(()));
}

#[test]
fn normalized_fraction_clamps_and_filters_non_finite() {
    assert_eq!(normalized_fraction(Some(-0.2), false), Some(0.0));
    assert_eq!(normalized_fraction(Some(0.42), false), Some(0.42));
    assert_eq!(normalized_fraction(Some(1.8), false), Some(1.0));
    assert_eq!(normalized_fraction(Some(f32::NAN), false), None);
    assert_eq!(normalized_fraction(Some(f32::INFINITY), false), None);
    assert_eq!(normalized_fraction(Some(0.5), true), None);
}

#[test]
fn compact_percent_reports_remaining_percentage_or_em_dash() {
    assert_eq!(compact_percent_text(Some(0.25), false), "75%");
    assert_eq!(compact_percent_text(Some(0.0), false), "100%");
    assert_eq!(compact_percent_text(Some(1.0), false), "0%");
    assert_eq!(compact_percent_text(None, false), "\u{2014}");
    assert_eq!(compact_percent_text(Some(0.5), true), "\u{2014}");
}

#[test]
fn capacity_bar_exposes_used_fraction_to_assistive_technology() {
    let observed = Rc::new(RefCell::new(FrameObservation::default()));
    let observed_r = Rc::clone(&observed);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(300.0),
            DevicePx(200.0),
        )));
        let surface = harness.platform().offscreens()[0].clone();
        surface.set_a11y_listener(true);
        harness.settle(16);

        let meter = surface
            .a11y_log()
            .into_iter()
            .flat_map(|update| update.nodes)
            .map(|(_, node)| node)
            .find(|node| node.role() == Role::ProgressIndicator)
            .expect("capacity meter in the accessibility tree");
        assert_eq!(meter.label(), Some("Drive"));
        assert_eq!(meter.numeric_value(), Some(0.25));

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(300.0, 200.0)
        .with_renderer(Box::new(move |_: &Arc<dyn Surface>, target| {
            let mut sink = RecordingSink::with_custom_shaders(Rc::clone(&observed_r));
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let gds = Gds::try_current().unwrap_or_else(|| Gds::install(Scope::default()));
            gds.appearance().motion().set_enabled(false);
            zgui::view! {
                CapacityBar(label = "Drive", fraction = Signal::stored_local(Some(0.25)))
            }
        })
        .expect("headless capacity meter");
}

#[test]
fn capacity_bar_indeterminate_animates_freezes_under_reduced_motion_and_clears_when_loaded() {
    let motion_slot: Rc<RefCell<Option<crate::app::appearance::Motion>>> =
        Rc::new(RefCell::new(None));
    let motion_d = Rc::clone(&motion_slot);
    let fraction_slot: Rc<RefCell<Option<RwSignal<Option<f32>, zgui::reactive::LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let fraction_d = Rc::clone(&fraction_slot);
    let observed = Rc::new(RefCell::new(FrameObservation::default()));
    let observed_r = Rc::clone(&observed);
    let observed_d = Rc::clone(&observed);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(240.0),
            DevicePx(80.0),
        )));
        harness.settle(8);

        let animated_id = CAPACITY_INDETERMINATE_SHADER.register().id().0;
        let static_id = CAPACITY_STATIC_SHADER.register().id().0;

        let draws_before = observed_d.borrow().draws;
        harness.run_for(Duration::from_millis(120), Duration::from_millis(16));
        {
            let obs = observed_d.borrow();
            assert!(
                obs.draws > draws_before + 2,
                "indeterminate capacity bar should keep animating frames"
            );
            assert_eq!(obs.shaded, vec![animated_id]);
            assert_eq!(obs.vectors, 0);
        }

        // Reduced motion swaps to static centered capsule and stops drawing.
        let motion = motion_d.borrow().expect("motion captured");
        motion.set_enabled(false);
        harness.run_for(Duration::from_millis(32), Duration::from_millis(16));
        assert_eq!(observed_d.borrow().shaded, vec![static_id]);
        let frozen_draws = observed_d.borrow().draws;
        harness.run_for(Duration::from_millis(300), Duration::from_millis(16));
        assert_eq!(
            observed_d.borrow().draws,
            frozen_draws,
            "reduced-motion indeterminate bar must request zero frames"
        );

        // Re-enable motion and supply a determinate fraction: indeterminate shader unmounts and
        // stops requesting frames once the width transition settles.
        motion.set_enabled(true);
        fraction_d
            .borrow()
            .expect("fraction signal captured")
            .set(Some(0.55));
        harness.run_for(Duration::from_millis(240), Duration::from_millis(16));
        assert!(
            observed_d.borrow().shaded.is_empty(),
            "determinate capacity bar must hide the indeterminate shader overlay"
        );
        let settled_draws = observed_d.borrow().draws;
        harness.run_for(Duration::from_millis(300), Duration::from_millis(16));
        assert_eq!(
            observed_d.borrow().draws,
            settled_draws,
            "settled determinate bar must request zero frames"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(240.0, 80.0)
        .with_renderer(Box::new(move |_: &Arc<dyn Surface>, target| {
            let mut sink = RecordingSink::with_custom_shaders(Rc::clone(&observed_r));
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let gds = Gds::try_current().unwrap_or_else(|| Gds::install(Scope::default()));
            gds.appearance().motion().set_enabled(true);
            *motion_slot.borrow_mut() = Some(*gds.appearance().motion());
            let fraction = RwSignal::new_local(None);
            *fraction_slot.borrow_mut() = Some(fraction);
            zgui::view! {
                CapacityBar(label = "Calculating…", fraction = fraction)
            }
        })
        .expect("headless capacity bar animation test");
}

#[cfg(feature = "files-e2e")]
#[test]
fn capacity_bar_indeterminate_advances_pixels_on_wgpu() {
    use zgui::render::{FrameOutcome, RenderCapabilities, RenderTarget, Renderer};
    use zgui_render_wgpu::{Pixels, SharedGraphics, WgpuRenderer, wgpu};

    let graphics = SharedGraphics::new();
    if graphics.open_gpu().is_err() {
        return;
    }

    fn read_rgb(pixels: &Pixels) -> Vec<[u8; 3]> {
        let raw = pixels.bytes();
        let bgra = pixels.is_bgra();
        raw.as_chunks::<4>()
            .0
            .iter()
            .map(|&[c0, c1, c2, _]| if bgra { [c2, c1, c0] } else { [c0, c1, c2] })
            .collect()
    }

    struct Capture {
        renderer: WgpuRenderer,
        latest: Rc<RefCell<Option<Vec<[u8; 3]>>>>,
    }

    impl Renderer for Capture {
        fn capabilities(&self) -> RenderCapabilities {
            self.renderer.capabilities()
        }
        fn configure(&mut self, target: RenderTarget) {
            self.renderer.configure(target);
        }
        fn target(&self) -> Option<RenderTarget> {
            self.renderer.target()
        }
        fn register_external(
            &mut self,
            texture: zgui::render::ExternalTexture,
        ) -> zgui::render::TextureHandle {
            self.renderer.register_external(texture)
        }
        fn release_external(&mut self, handle: zgui::render::TextureHandle) {
            self.renderer.release_external(handle);
        }
        fn memory(&self) -> zgui::render::MemoryReport {
            self.renderer.memory()
        }
        fn draw(
            &mut self,
            scene: &zgui::scene::Scene,
            damage: &zgui::bits::DamageSet,
        ) -> FrameOutcome {
            let outcome = self.renderer.draw(scene, damage);
            let pixels = self
                .renderer
                .read_presented()
                .unwrap_or_else(|| self.renderer.read_composed());
            *self.latest.borrow_mut() = Some(read_rgb(&pixels));
            outcome
        }
        fn texture_sink(&mut self) -> &mut dyn zgui::atlas::TextureSink {
            self.renderer.texture_sink()
        }
    }

    let latest: Rc<RefCell<Option<Vec<[u8; 3]>>>> = Rc::new(RefCell::new(None));
    let latest_r = Rc::clone(&latest);
    let latest_d = Rc::clone(&latest);
    let gfx = graphics.clone();

    let css = ":root { --gds-foreground: #18181b; --gds-muted-foreground: #71717a; --gds-primary: #2563eb; }
               .stage { display: flex; align-items: center; width: 100%; height: 100%; padding: 12px; background-color: #ffffff; }";

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(220.0),
            DevicePx(48.0),
        )));
        harness.settle(8);

        let first = latest_d.borrow().clone().expect("initial frame rendered");
        let blue_pixels = first
            .iter()
            .filter(|&&[r, g, b]| u16::from(b) > 180 && u16::from(b) > u16::from(r) + 80 && g < 160)
            .count();
        assert!(
            blue_pixels > 20,
            "indeterminate wave must render primary accent pixels: {blue_pixels}"
        );

        harness.run_for(Duration::from_millis(320), Duration::from_millis(16));
        let later = latest_d.borrow().clone().expect("animated frame rendered");
        assert_ne!(
            first, later,
            "indeterminate wave pixels must advance smoothly across frames"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(220.0, 48.0)
        .with_stylesheet(css)
        .with_renderer(Box::new(
            move |_: &Arc<dyn Surface>, target: RenderTarget| {
                let r = gfx.renderer_offscreen(target, wgpu::TextureFormat::Rgba8Unorm, false)?;
                Ok::<_, AppError>(Box::new(Capture {
                    renderer: r,
                    latest: Rc::clone(&latest_r),
                }) as Box<dyn Renderer>)
            },
        ))
        .run_on(driver, move || {
            let gds = Gds::try_current().unwrap_or_else(|| Gds::install(Scope::default()));
            gds.appearance().motion().set_enabled(true);
            zgui::view! {
                box(class = "stage") {
                    CapacityBar(label = "Calculating…")
                }
            }
        })
        .expect("headless wgpu capacity bar pixel test");
}
