use std::time::Duration;

use zgui::app::app;
use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
use zgui::prelude::*;
use zgui::reactive::{Mounted, RwSignal, install};
use zgui::vocab::{KeyEvent, KeyState, Modifiers, Timestamp};
use zgui_platform_headless::Harness;

use super::{
    HelpDialogProps, HelpPageProps, OpenHelp, Shortcut, ShortcutHeadingProps, ShortcutRowProps,
    ShortcutSectionProps,
};

#[derive(Default)]
struct NullRenderer {
    target: Option<zgui::render::RenderTarget>,
    atlas: zgui::atlas::MemorySink,
}

impl zgui::render::Renderer for NullRenderer {
    fn capabilities(&self) -> zgui::render::RenderCapabilities {
        zgui::render::RenderCapabilities::MINIMAL
    }

    fn configure(&mut self, target: zgui::render::RenderTarget) {
        self.target = Some(target);
    }

    fn target(&self) -> Option<zgui::render::RenderTarget> {
        self.target
    }

    fn draw(
        &mut self,
        _scene: &zgui::scene::Scene,
        _damage: &zgui::bits::DamageSet,
    ) -> zgui::render::FrameOutcome {
        zgui::render::FrameOutcome::Presented(zgui::render::FrameStats {
            vector_passes: 0,
            draw_calls: 0,
            damage_px: 0,
            bytes_uploaded: 0,
            memory: zgui::render::MemoryReport::ZERO,
        })
    }

    fn register_external(
        &mut self,
        _texture: zgui::render::ExternalTexture,
    ) -> zgui::render::TextureHandle {
        zgui::render::TextureHandle(0)
    }

    fn release_external(&mut self, _handle: zgui::render::TextureHandle) {}

    fn memory(&self) -> zgui::render::MemoryReport {
        zgui::render::MemoryReport::ZERO
    }

    fn texture_sink(&mut self) -> &mut dyn zgui::atlas::TextureSink {
        &mut self.atlas
    }
}

#[test]
fn help_components_build_sections_shortcut_ranges_and_dialog_dismissal() {
    install().ok();
    let scope = Mounted::new();
    scope.with(|| {
        let _token = OpenHelp;
        let _view = view! {
            HelpPage {
                ShortcutSection {
                    ShortcutHeading { "Navigation" }
                    ShortcutRow(
                        label = "Back",
                        shortcut = Shortcut::parse("Alt+Left").expect("valid Alt+Left shortcut"),
                    )
                    ShortcutRow(
                        label = "Switch tab",
                        shortcut = Shortcut::parse("Ctrl+1").expect("valid Ctrl+1 shortcut"),
                        range_end = Shortcut::parse("Ctrl+9"),
                    )
                }
            }
        };
    });
    scope.unmount();

    let open_cell = std::rc::Rc::new(std::cell::RefCell::new(None));
    let open_for_view = std::rc::Rc::clone(&open_cell);
    let handler = app()
        .with_title("help-test")
        .with_application_id("dev.gds.HelpTest")
        .with_size(800.0, 600.0)
        .with_stylesheet(":root { display: flex; width: 100%; height: 100%; }")
        .with_renderer(Box::new(
            move |_surface: &std::sync::Arc<dyn Surface>, target: zgui::render::RenderTarget| {
                let mut renderer = NullRenderer::default();
                zgui::render::Renderer::configure(&mut renderer, target);
                Ok::<_, zgui::Error>(Box::new(renderer) as Box<dyn zgui::render::Renderer>)
            },
        ))
        .into_handler(move || {
            let open = RwSignal::new_local(true);
            *open_for_view.borrow_mut() = Some(open);
            view! {
                HelpDialog(open = open, title = "Keyboard Shortcuts") {
                    ShortcutSection {
                        ShortcutHeading { "General" }
                        ShortcutRow(
                            label = "Help",
                            shortcut = Shortcut::parse("F1").expect("F1 shortcut"),
                        )
                    }
                }
            }
        })
        .expect("build headless help dialog test");

    handler
        .drive(|app| -> Result<(), PlatformError> {
            let mut harness: Harness<Box<dyn AppHandler>> = Harness::new(app);
            for _ in 0..4 {
                harness.pump();
            }
            harness.deliver_to_first(SurfaceEvent::Focused(true));
            harness.pump();
            let open = open_cell.borrow().expect("open signal");
            assert!(open.get_untracked());

            let alt_c = KeyEvent::character("c");
            harness.deliver_to_first(SurfaceEvent::Key {
                state: KeyState::Pressed,
                event: alt_c.clone(),
                modifiers: Modifiers::ALT,
                timestamp: Timestamp::from_origin(Duration::from_millis(10)),
            });
            harness.deliver_to_first(SurfaceEvent::Key {
                state: KeyState::Released,
                event: alt_c,
                modifiers: Modifiers::ALT,
                timestamp: Timestamp::from_origin(Duration::from_millis(15)),
            });
            for _ in 0..4 {
                harness.pump();
            }
            assert!(!open.get_untracked(), "Alt+C should dismiss HelpDialog");
            harness.shut_down();
            Ok(())
        })
        .expect("drive headless help dialog test");
}
