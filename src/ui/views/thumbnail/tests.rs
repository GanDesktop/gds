use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use zgui::app::Fonts;
use zgui::geom::{DevicePx, Size};
use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
use zgui::runtime::AppError;
use zgui_platform_headless::Harness;

use super::{ThumbnailProps, ViewFn};
use crate::service::file_inspection::{Kind, Source};
use crate::ui::file_inspection::{Cache, Options};

#[test]
fn unrequested_and_unavailable_thumbnails_omit_status_and_render_custom_fallback() {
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
            DevicePx(200.0),
            DevicePx(200.0),
        )));
        if let Some(surface) = harness.platform().offscreens().first() {
            surface.set_a11y_listener(true);
        }
        harness.settle(8);

        let surface = harness.platform().offscreens()[0].clone();
        let mut nodes = HashMap::new();
        for update in surface.a11y_log() {
            for (id, node) in update.nodes {
                nodes.insert(id, node);
            }
        }

        let texts: Vec<String> = nodes
            .values()
            .filter_map(|n| n.value().or_else(|| n.label()).map(str::to_owned))
            .collect();
        assert!(
            texts.iter().any(|t| t == "Custom fallback artwork"),
            "expected custom fallback view in {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t == "Preview unavailable"),
            "NotRequested/Unavailable must not show 'Preview unavailable' in {texts:?}"
        );
        assert!(
            nodes.values().all(|n| format!("{:?}", n.role()) != "Image"),
            "NotRequested/Unavailable with text fallbacks must mount zero Image nodes"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
            .with_fonts(Fonts::shipped_only())
            .with_size(200.0, 200.0)
            .with_renderer(Box::new(|_: &Arc<dyn Surface>, target| {
                let mut sink = Sink::default();
                zgui::render::Renderer::configure(&mut sink, target);
                Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
            }))
            .run_on(driver, move || {
                let disabled_cache = Cache::new(Options {
                    capacity: 0,
                    workers: 0,
                    ..Options::default()
                });
                let image_src = Source {
                    path: PathBuf::from("/tmp/unrequested-huge.png"),
                    kind: Kind::Image,
                    mime: None,
                    mime_ancestors: Vec::new(),
                    size: Some(64),
                    modified: None,
                };
                let folder_src = Source {
                    path: PathBuf::from("/tmp/folder"),
                    kind: Kind::Directory,
                    mime: None,
                    mime_ancestors: Vec::new(),
                    size: None,
                    modified: None,
                };
                zgui::view! {
                    column {
                        Thumbnail(
                            cache = disabled_cache.clone(),
                            source = image_src,
                            show_status = true,
                            fallback = ViewFn::new(|| zgui::view! { text { "Custom fallback artwork" } }),
                        )
                        Thumbnail(
                            cache = disabled_cache,
                            source = folder_src,
                            show_status = true,
                            fallback = ViewFn::new(|| zgui::view! { text { "Unavailable folder fallback" } }),
                        )
                    }
                }
            })
            .expect("headless Thumbnail test ran");
}
