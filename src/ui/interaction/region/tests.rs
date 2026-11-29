use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use zgui::geom::{CssPx, Point};
use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
use zgui::prelude::*;
use zgui::runtime::AppError;
use zgui::view;
use zgui::vocab::{
    Key, KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction,
    PointerButton, PointerEvent, Timestamp,
};
use zgui_platform_headless::Harness;

use super::{RegionProps, is_focus_visible};
use crate::ui::Shortcut;

#[derive(Debug, Default)]
struct HeadlessSink {
    atlas: zgui::atlas::MemorySink,
    target: Option<zgui::render::RenderTarget>,
}

impl zgui::render::Renderer for HeadlessSink {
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
        _texture: zgui::render::ExternalTexture,
    ) -> zgui::render::TextureHandle {
        zgui::render::TextureHandle(0)
    }
    fn release_external(&mut self, _handle: zgui::render::TextureHandle) {}
    fn memory(&self) -> zgui::render::MemoryReport {
        zgui::render::MemoryReport::default()
    }
    fn draw(
        &mut self,
        _scene: &zgui::scene::Scene,
        _damage: &zgui::bits::DamageSet,
    ) -> zgui::render::FrameOutcome {
        zgui::render::FrameOutcome::Presented(zgui::render::FrameStats::default())
    }
    fn texture_sink(&mut self) -> &mut dyn zgui::atlas::TextureSink {
        &mut self.atlas
    }
}

#[test]
fn region_shows_contour_only_on_direct_keyboard_focus_never_on_bubbling_child_or_pointer() {
    let region_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
    let child_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
    let visible_probe: Rc<RefCell<Option<Signal<bool, zgui::reactive::LocalStorage>>>> =
        Rc::new(RefCell::new(None));

    let region_view = Rc::clone(&region_slot);
    let child_view = Rc::clone(&child_slot);
    let probe_view = Rc::clone(&visible_probe);

    let region_check = Rc::clone(&region_slot);
    let child_check = Rc::clone(&child_slot);
    let probe_check = Rc::clone(&visible_probe);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.settle(4);

        let region_ref = region_check.borrow().expect("region ref");
        let child_ref = child_check.borrow().expect("child ref");
        let probe = probe_check.borrow().expect("visible probe");

        // 1. Tab focuses Region directly via keyboard -> focus_visible == true.
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::named(NamedKey::Tab, PhysicalKey::Code(KeyCode::Tab)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert!(
            probe.get_untracked(),
            "direct keyboard focus on Region must enable focus_visible"
        );

        // 2. Next Tab moves focus to child control inside Region (bubbling FOCUS_IN!) ->
        // Region MUST NOT stay focus_visible!
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::named(NamedKey::Tab, PhysicalKey::Code(KeyCode::Tab)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert!(child_ref.get_untracked().is_some(), "child control mounted");
        assert!(
            !probe.get_untracked(),
            "bubbling FOCUS_IN from child control must NEVER light ancestor Region contour"
        );

        // 3. Pointer click on Region itself -> focus_visible MUST stay false!
        let bounds = region_ref.window_bounds().expect("region bounds");
        let scale = region_ref.scale().max(1.0);
        let pt = Point::new(
            CssPx((bounds.origin.x.0 + 4.0) / scale),
            CssPx((bounds.origin.y.0 + 4.0) / scale),
        );
        for (action, ev) in [
            (PointerAction::Moved, PointerEvent::mouse(pt)),
            (
                PointerAction::Pressed,
                PointerEvent::mouse(pt).with_button(PointerButton::Primary),
            ),
            (
                PointerAction::Released,
                PointerEvent::mouse(pt).with_button(PointerButton::Primary),
            ),
        ] {
            harness.deliver_to_first(SurfaceEvent::Pointer {
                action,
                event: ev,
                modifiers: Modifiers::NONE,
                timestamp: Timestamp::ORIGIN,
            });
        }
        harness.settle(4);
        assert!(
            !probe.get_untracked(),
            "pointer focus on Region must not show keyboard contour"
        );

        let _ = Key::character("l");
        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("gds-region-focus-test")
        .with_size(320.0, 200.0)
        .with_renderer(Box::new(|_surface: &Arc<dyn Surface>, target| {
            let mut renderer = HeadlessSink::default();
            zgui::render::Renderer::configure(&mut renderer, target);
            Ok::<_, AppError>(Box::new(renderer) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let r_ref = NodeRef::new();
            let c_ref = NodeRef::new();
            *region_view.borrow_mut() = Some(r_ref);
            *child_view.borrow_mut() = Some(c_ref);
            *probe_view.borrow_mut() = Some(Signal::derive_local(move || is_focus_visible(r_ref)));

            view! {
                Region(
                    node_ref = r_ref,
                    shortcut = Shortcut::parse("Alt+L").expect("Alt+L"),
                    style:width = "200px",
                    style:height = "120px",
                ) {
                    control(
                        node_ref = c_ref,
                        tabindex = Focus::Sequential,
                        style:display = "flex",
                        style:width = "80px",
                        style:height = "32px",
                        style:margin-top = "40px",
                    ) {
                        "Child"
                    }
                }
            }
        })
        .expect("headless region focus test ran");
}
