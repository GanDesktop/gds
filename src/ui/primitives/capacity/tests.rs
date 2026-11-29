use std::sync::Arc;

use zgui::app::Fonts;
use zgui::geom::{DevicePx, Size};
use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
use zgui::prelude::*;
use zgui::runtime::AppError;
use zgui::vocab::Role;
use zgui_platform_headless::Harness;

use super::{CapacityBarProps, compact_percent_text, normalized_fraction};
use crate::app::Gds;
use crate::service::task_manager::Scope;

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
    #[derive(Default)]
    struct Sink {
        atlas: zgui::atlas::MemorySink,
        target: Option<zgui::render::RenderTarget>,
    }

    impl zgui::render::Renderer for Sink {
        fn capabilities(&self) -> zgui::render::RenderCapabilities {
            zgui::render::RenderCapabilities::MINIMAL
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
            _: &zgui::scene::Scene,
            _: &zgui::bits::DamageSet,
        ) -> zgui::render::FrameOutcome {
            zgui::render::FrameOutcome::Presented(zgui::render::FrameStats::default())
        }
        fn texture_sink(&mut self) -> &mut dyn zgui::atlas::TextureSink {
            &mut self.atlas
        }
    }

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
        .with_renderer(Box::new(|_: &Arc<dyn Surface>, target| {
            let mut sink = Sink::default();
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
