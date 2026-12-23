use std::collections::HashMap;
use std::path::PathBuf;

use zgui::app::Fonts;
use zgui::geom::{DevicePx, Size};
use zgui::platform::{AppHandler, PlatformError, SurfaceEvent};
use zgui::view::AnyView;
use zgui_platform_headless::Harness;

use super::ThumbnailProps;
use crate::app::test_support::noop_renderer;
use crate::service::file_inspection::{Kind, Source};
use crate::ui::file_inspection::{Cache, Options};

#[test]
fn unrequested_and_unavailable_thumbnails_omit_status_and_render_custom_fallback() {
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
            .with_renderer(Box::new(noop_renderer))
            .run_on(driver, move || {
                let disabled_cache = Cache::with_scope(
                    crate::service::task_manager::Scope::default(),
                    Options {
                        capacity: 0,
                        workers: 0,
                        ..Options::default()
                    },
                );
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
                            fallback = || AnyView::new(zgui::view! { text { "Custom fallback artwork" } }),
                        )
                        Thumbnail(
                            cache = disabled_cache,
                            source = folder_src,
                            show_status = true,
                            fallback = || AnyView::new(zgui::view! { text { "Unavailable folder fallback" } }),
                        )
                    }
                }
            })
            .expect("headless Thumbnail test ran");
}
