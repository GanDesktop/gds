use std::cell::RefCell;
use std::rc::Rc;

use zgui::app::Fonts;
use zgui::geom::{CssPx, DevicePx, Point, Size};
use zgui::platform::{AppHandler, PlatformError, SurfaceEvent};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal, UnsyncCallback};
use zgui::view;
use zgui::vocab::{
    KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction, PointerButton,
    PointerEvent, Role, Timestamp,
};
use zgui_platform_headless::Harness;

use super::ToggleSwitchProps;
use crate::app::{Gds, test_support::noop_renderer};
use crate::service::task_manager::Scope;
use crate::ui::forms::field::FieldLabelProps;

fn space_key_event() -> KeyEvent {
    KeyEvent::named(NamedKey::Space, PhysicalKey::Code(KeyCode::Space))
}

fn enter_key_event() -> KeyEvent {
    KeyEvent::named(NamedKey::Enter, PhysicalKey::Code(KeyCode::Enter))
}

#[test]
fn toggle_switch_exposes_its_label_and_ignores_input_when_disabled() {
    let disabled_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
    let disabled_val_slot: Rc<RefCell<Option<RwSignal<bool, LocalStorage>>>> =
        Rc::new(RefCell::new(None));

    let disabled_driver = Rc::clone(&disabled_slot);
    let disabled_val_driver = Rc::clone(&disabled_val_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(400.0),
            DevicePx(300.0),
        )));
        if let Some(surface) = harness.platform().offscreens().first() {
            surface.set_a11y_listener(true);
        }
        harness.settle(16);

        // Verify a11y Role::Switch + labelled_by wiring.
        let surface = harness.platform().offscreens()[0].clone();
        let switch_nodes: Vec<_> = surface
            .a11y_log()
            .into_iter()
            .flat_map(|u| u.nodes)
            .filter(|(_, n)| n.role() == Role::Switch)
            .collect();
        assert!(
            switch_nodes
                .iter()
                .any(|(_, n)| !n.labelled_by().is_empty()),
            "ToggleSwitch must expose Role::Switch with labelled_by"
        );

        // Clicking or pressing Space on a disabled ToggleSwitch must not mutate `checked`.
        let dis_node = disabled_driver.borrow().expect("disabled ref");
        let scale = dis_node.scale().max(1.0);
        let dis_bounds = dis_node.window_bounds().expect("disabled bounds");
        let dis_pt = Point::new(
            CssPx((dis_bounds.origin.x.0 + dis_bounds.size.width.0 * 0.5) / scale),
            CssPx((dis_bounds.origin.y.0 + dis_bounds.size.height.0 * 0.5) / scale),
        );
        for action in [PointerAction::Pressed, PointerAction::Released] {
            harness.deliver_to_first(SurfaceEvent::Pointer {
                action,
                event: PointerEvent::mouse(dis_pt).with_button(PointerButton::Primary),
                modifiers: Modifiers::NONE,
                timestamp: Timestamp::ORIGIN,
            });
        }
        for state in [KeyState::Pressed, KeyState::Released] {
            harness.deliver_to_first(SurfaceEvent::Key {
                state,
                event: space_key_event(),
                modifiers: Modifiers::NONE,
                timestamp: Timestamp::ORIGIN,
            });
        }
        harness.settle(8);

        let dis_val = disabled_val_driver.borrow().expect("disabled signal");
        assert!(
            !dis_val.get_untracked(),
            "disabled ToggleSwitch must ignore click and Space activation"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(400.0, 300.0)
        .run_on(driver, move || {
            let gds = Gds::install(Scope::default());
            let _ = gds.appearance().install_window_sheet();

            let title_ref = NodeRef::new();
            let dis_track = NodeRef::new();
            let dis_checked = RwSignal::new_local(false);

            *disabled_slot.borrow_mut() = Some(dis_track);
            *disabled_val_slot.borrow_mut() = Some(dis_checked);

            view! {
                column(style:gap = "12px", style:padding = "16px") {
                    FieldLabel(node_ref = title_ref) {"Rounded corners"}
                    ToggleSwitch(labelled_by = title_ref)
                    ToggleSwitch(
                        checked = dis_checked,
                        disabled = true,
                        label = "Disabled switch",
                        node_ref = dis_track,
                    )
                }
            }
        })
        .expect("labelled and disabled switches");
}

#[test]
fn toggle_switch_toggles_on_click_space_and_enter() {
    let track_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
    let checked_slot: Rc<RefCell<Option<RwSignal<bool, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let changes_slot: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));

    let track_driver = Rc::clone(&track_slot);
    let checked_driver = Rc::clone(&checked_slot);
    let changes_driver = Rc::clone(&changes_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(400.0),
            DevicePx(300.0),
        )));
        harness.settle(8);

        let track = track_driver.borrow().expect("track ref");
        let checked = checked_driver.borrow().expect("checked signal");
        let scale = track.scale().max(1.0);
        let tr = track.window_bounds().expect("track bounds");
        let click_pt = Point::new(
            CssPx((tr.origin.x.0 + tr.size.width.0 * 0.5) / scale),
            CssPx((tr.origin.y.0 + tr.size.height.0 * 0.5) / scale),
        );

        for action in [PointerAction::Pressed, PointerAction::Released] {
            harness.deliver_to_first(SurfaceEvent::Pointer {
                action,
                event: PointerEvent::mouse(click_pt).with_button(PointerButton::Primary),
                modifiers: Modifiers::NONE,
                timestamp: Timestamp::ORIGIN,
            });
        }
        harness.pump();
        assert!(checked.get_untracked());

        for key in [space_key_event(), enter_key_event()] {
            for state in [KeyState::Pressed, KeyState::Released] {
                harness.deliver_to_first(SurfaceEvent::Key {
                    state,
                    event: key.clone(),
                    modifiers: Modifiers::NONE,
                    timestamp: Timestamp::ORIGIN,
                });
            }
            harness.pump();
        }
        assert!(checked.get_untracked());
        assert_eq!(*changes_driver.borrow(), vec![true, false, true]);

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(400.0, 300.0)
        .run_on(driver, move || {
            let _gds = Gds::install(Scope::default());
            let track = NodeRef::new();
            let checked = RwSignal::new_local(false);
            let changes = Rc::clone(&changes_slot);
            *track_slot.borrow_mut() = Some(track);
            *checked_slot.borrow_mut() = Some(checked);
            view! {
                box(style:padding = "24px") {
                    ToggleSwitch(
                        checked = checked,
                        node_ref = track,
                        label = "Enable animations",
                        on_change = UnsyncCallback::new(move |next| {
                            changes.borrow_mut().push(next);
                        }),
                    )
                }
            }
        })
        .expect("ToggleSwitch toggle contract test ran");
}
