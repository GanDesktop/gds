use std::sync::{Arc, Mutex};

use zgui::app::Fonts;
use zgui::geom::{CssPx, DevicePx, Point, Size};
use zgui::platform::{AppHandler, PlatformError, SurfaceEvent};
use zgui::prelude::*;
use zgui::reactive::UnsyncCallback;
use zgui::view;
use zgui::vocab::{
    KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction, PointerButton,
    PointerEvent, Role, Timestamp,
};
use zgui_platform_headless::Harness;

use super::{SplitDividerProps, SplitRange, SplitVariant};
use crate::app::test_support::noop_renderer;

#[test]
fn split_divider_drags_steps_and_switches_passive_mode() {
    let val_slot: Arc<Mutex<Option<zgui::reactive::RwSignal<f32, zgui::reactive::LocalStorage>>>> =
        Arc::new(Mutex::new(None));
    let res_slot: Arc<Mutex<Option<zgui::reactive::RwSignal<bool, zgui::reactive::LocalStorage>>>> =
        Arc::new(Mutex::new(None));
    let committed: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));

    let val_driver = Arc::clone(&val_slot);
    let res_driver = Arc::clone(&res_slot);
    let committed_driver = Arc::clone(&committed);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(400.0),
            DevicePx(400.0),
        )));
        harness.settle(32);
        let surface = harness.platform().offscreens()[0].clone();

        let has_splitter = surface
            .a11y_log()
            .into_iter()
            .flat_map(|u| u.nodes)
            .any(|(_, node)| node.role() == Role::Splitter);
        assert!(
            has_splitter,
            "interactive SplitDivider must expose Role::Splitter"
        );

        // Drag handle at y = 200 upward by 45px -> 150 + 45 = 195.
        let down_pos = Point::new(CssPx(100.0), CssPx(200.0));
        let move_pos = Point::new(CssPx(100.0), CssPx(155.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(down_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(8);
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(move_pos),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(8);
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(move_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);

        let cur = val_driver
            .lock()
            .expect("lock")
            .expect("sig")
            .get_untracked();
        assert!(
            (cur - 195.0).abs() < 0.5,
            "expected 195.0 after upward drag, got {cur}"
        );
        assert_eq!(
            committed_driver.lock().expect("lock").last().copied(),
            Some(195.0)
        );

        // Keyboard ArrowUp steps +12px -> 207.0; End snaps to 260.0.
        let up_key = KeyEvent::named(NamedKey::ArrowUp, PhysicalKey::Code(KeyCode::ArrowUp));
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: up_key.clone(),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Released,
            event: up_key,
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(8);
        let cur = val_driver
            .lock()
            .expect("lock")
            .expect("sig")
            .get_untracked();
        assert!(
            (cur - 207.0).abs() < 0.5,
            "expected 207.0 after ArrowUp, got {cur}"
        );

        let end_key = KeyEvent::named(NamedKey::End, PhysicalKey::Code(KeyCode::End));
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: end_key.clone(),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Released,
            event: end_key,
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(8);
        let cur = val_driver
            .lock()
            .expect("lock")
            .expect("sig")
            .get_untracked();
        assert!(
            (cur - 260.0).abs() < 0.5,
            "expected 260.0 after End, got {cur}"
        );

        // Switching resizable = false switches cleanly to passive line.
        res_driver.lock().expect("lock").expect("sig").set(false);
        zgui::reactive::flush();
        harness.settle(16);

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(400.0, 400.0)
        .run_on(driver, move || {
            let value = zgui::reactive::RwSignal::new_local(150.0_f32);
            let resizable = zgui::reactive::RwSignal::new_local(true);
            let range = Signal::stored_local(SplitRange::new(40.0, 260.0));
            *val_slot.lock().expect("lock") = Some(value);
            *res_slot.lock().expect("lock") = Some(resizable);
            let commits = Arc::clone(&committed);

            view! {
                column(style:width = "100%", style:height = "100%") {
                    box(style:width = "100%", style:height = "200px") {}
                    SplitDivider(
                        value = Signal::from(value),
                        range = range,
                        variant = SplitVariant::Subtle,
                        resizable = Signal::from(resizable),
                        label = Signal::stored_local("Resize section".to_owned()),
                        on_change = UnsyncCallback::new(move |next: f32| value.set(next)),
                        on_commit = Some(UnsyncCallback::new(move |next: f32| {
                            commits.lock().expect("lock").push(next);
                        }))
                    )
                    box(style:width = "100%", style:flex = "1 1 0px") {}
                }
            }
        })
        .expect("split divider test runs");
}
