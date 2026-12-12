use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use zgui::app::Fonts;
use zgui::geom::{DevicePx, Size};
use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
use zgui::runtime::AppError;
use zgui::vocab::Role;
use zgui_platform_headless::Harness;

use super::{SPINNER_SHADER, SPINNER_STATIC_SHADER, SpinnerProps};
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
fn spinner_shaders_validate_against_wgpu_reflection() {
    assert_eq!(SPINNER_SHADER.validate(), Ok(()));
    assert_eq!(SPINNER_STATIC_SHADER.validate(), Ok(()));
}

#[test]
fn spinner_exposes_status_when_labelled_and_stays_decorative_without_label() {
    let observed = Rc::new(RefCell::new(FrameObservation::default()));
    let observed_for_renderer = Rc::clone(&observed);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(200.0),
            DevicePx(120.0),
        )));
        let surface = harness.platform().offscreens()[0].clone();
        surface.set_a11y_listener(true);
        harness.settle(16);

        let nodes: Vec<_> = surface
            .a11y_log()
            .into_iter()
            .flat_map(|update| update.nodes)
            .map(|(_, node)| node)
            .collect();
        let statuses: Vec<_> = nodes
            .iter()
            .filter(|node| node.role() == Role::Status)
            .collect();
        assert_eq!(
            statuses.len(),
            1,
            "only the labelled spinner should announce Role::Status"
        );
        assert_eq!(statuses[0].label(), Some("Loading files"));
        assert!(statuses[0].is_busy());

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(200.0, 120.0)
        .with_renderer(Box::new(move |_: &Arc<dyn Surface>, target| {
            let mut sink = RecordingSink::with_custom_shaders(Rc::clone(&observed_for_renderer));
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let gds = Gds::try_current().unwrap_or_else(|| Gds::install(Scope::default()));
            gds.appearance().motion().set_enabled(false);
            zgui::view! {
                row {
                    Spinner(label = "Loading files")
                    Spinner(size = 24.0)
                }
            }
        })
        .expect("headless spinner accessibility test");
}

#[test]
fn spinner_animates_with_coverage_shader_and_freezes_under_reduced_motion() {
    let motion_slot: Rc<RefCell<Option<crate::app::appearance::Motion>>> =
        Rc::new(RefCell::new(None));
    let motion_for_driver = Rc::clone(&motion_slot);
    let observed = Rc::new(RefCell::new(FrameObservation::default()));
    let observed_for_renderer = Rc::clone(&observed);
    let observed_for_driver = Rc::clone(&observed);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(200.0),
            DevicePx(120.0),
        )));
        harness.settle(8);

        let animated_id = SPINNER_SHADER.register().id().0;
        let static_id = SPINNER_STATIC_SHADER.register().id().0;

        let draws_before = observed_for_driver.borrow().draws;
        harness.run_for(Duration::from_millis(120), Duration::from_millis(16));
        {
            let obs = observed_for_driver.borrow();
            assert!(
                obs.draws > draws_before + 2,
                "animated spinner should continue advancing frames: before={draws_before}, after={}",
                obs.draws
            );
            assert_eq!(obs.shaded, vec![animated_id]);
            assert_eq!(obs.vectors, 0, "spinner must not trigger path rasteriser");
        }
        assert!(
            harness.parked_deadline().is_some(),
            "animated spinner should leave an active frame deadline"
        );

        // Enable reduced motion: animation must freeze to the static arc with zero further draws.
        let motion = motion_for_driver.borrow().expect("motion handle captured");
        motion.set_enabled(false);
        harness.run_for(Duration::from_millis(32), Duration::from_millis(16));
        {
            let obs = observed_for_driver.borrow();
            assert_eq!(obs.shaded, vec![static_id]);
            assert_eq!(obs.vectors, 0);
        }
        let frozen_draws = observed_for_driver.borrow().draws;
        harness.run_for(Duration::from_millis(500), Duration::from_millis(16));
        assert_eq!(
            observed_for_driver.borrow().draws,
            frozen_draws,
            "reduced-motion spinner must request zero frames while idle"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(200.0, 120.0)
        .with_renderer(Box::new(move |_: &Arc<dyn Surface>, target| {
            let mut sink = RecordingSink::with_custom_shaders(Rc::clone(&observed_for_renderer));
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let gds = Gds::try_current().unwrap_or_else(|| Gds::install(Scope::default()));
            gds.appearance().motion().set_enabled(true);
            *motion_slot.borrow_mut() = Some(*gds.appearance().motion());
            zgui::view! {
                Spinner(size = 24.0)
            }
        })
        .expect("headless spinner reduced-motion test");
}
