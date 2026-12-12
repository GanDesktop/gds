use zgui::geom::{Css, CssPx, Point, Rect, Size};
use zgui::reactive::{Mounted, RwSignal, Signal, install, prelude::*};
use zgui::vocab::{Key, Modifiers, NamedKey};

use super::{
    EDGE_INSET, EDGE_MARGIN, HintPlacement, KeytipHost, KeytipRegistry, LabelSlot,
    ModalRegistration, held_after_key_down, held_after_key_up, place_labels, rects_intersect,
    scope_allows,
};
use crate::ui::shortcut::{HeldModifier, Shortcut};

fn window_content() -> Rect<CssPx, Css> {
    Rect::new(
        Point::new(CssPx(20.0), CssPx(20.0)),
        Size::new(CssPx(1240.0), CssPx(780.0)),
    )
}

fn slot(anchor: Rect<CssPx, Css>, width: f32, height: f32, placement: HintPlacement) -> LabelSlot {
    LabelSlot {
        anchor,
        size: Size::new(CssPx(width), CssPx(height)),
        placement,
    }
}

fn icon_button(x: f32, y: f32) -> Rect<CssPx, Css> {
    Rect::new(
        Point::new(CssPx(x), CssPx(y)),
        Size::new(CssPx(32.0), CssPx(32.0)),
    )
}

fn label_rects(slots: &[LabelSlot], content: Rect<CssPx, Css>) -> Vec<Rect<CssPx, Css>> {
    place_labels(slots, content)
        .into_iter()
        .zip(slots)
        .map(|(origin, s)| Rect::new(origin, s.size))
        .collect()
}

fn assert_clear_and_inside(rects: &[Rect<CssPx, Css>], content: Rect<CssPx, Css>) {
    let c_left = content.origin.x.0;
    let c_top = content.origin.y.0;
    let c_right = c_left + content.size.width.0;
    let c_bottom = c_top + content.size.height.0;

    for (idx, rect) in rects.iter().enumerate() {
        let r_left = rect.origin.x.0;
        let r_top = rect.origin.y.0;
        let r_right = r_left + rect.size.width.0;
        let r_bottom = r_top + rect.size.height.0;
        assert!(
            r_left >= c_left + EDGE_MARGIN
                && r_right <= c_right - EDGE_MARGIN
                && r_top >= c_top + EDGE_MARGIN
                && r_bottom <= c_bottom - EDGE_MARGIN,
            "label {idx} at {rect:?} left content {content:?}"
        );
        for other in &rects[idx + 1..] {
            assert!(
                !rects_intersect(*rect, *other),
                "label {idx} at {rect:?} overlaps {other:?}"
            );
        }
    }
}

#[test]
fn passive_ctrl_and_alt_hold_state_updates_immediately_on_press_and_release() {
    // Pressing Ctrl alone (even when backend sends modifiers = NONE on KeyDown) arms Ctrl immediately.
    assert_eq!(
        held_after_key_down(&Key::Named(NamedKey::Control), Modifiers::NONE),
        Some(HeldModifier::Ctrl)
    );
    // Holding Shift alongside Ctrl or Alt stays in the same modifier group.
    assert_eq!(
        held_after_key_down(&Key::Named(NamedKey::Shift), Modifiers::CONTROL),
        Some(HeldModifier::Ctrl)
    );
    assert_eq!(
        held_after_key_down(&Key::character("X"), Modifiers::ALT | Modifiers::SHIFT),
        Some(HeldModifier::Alt)
    );
    // Ctrl+Alt and AltGraph suppress hints immediately.
    assert_eq!(
        held_after_key_down(&Key::Named(NamedKey::Alt), Modifiers::CONTROL),
        None
    );
    assert_eq!(
        held_after_key_down(&Key::Named(NamedKey::AltGraph), Modifiers::NONE),
        None
    );
    // Releasing Ctrl while Shift remains held clears keytips immediately.
    assert_eq!(
        held_after_key_up(
            &Key::Named(NamedKey::Control),
            Modifiers::CONTROL | Modifiers::SHIFT
        ),
        None
    );
    // Releasing Shift while Alt remains held keeps Alt active.
    assert_eq!(
        held_after_key_up(
            &Key::Named(NamedKey::Shift),
            Modifiers::ALT | Modifiers::SHIFT
        ),
        Some(HeldModifier::Alt)
    );
}

#[test]
fn registry_and_modal_dialog_scope_suppress_workspace_hints() {
    install().ok();
    let scope = Mounted::new();
    scope.with(|| {
        let active = RwSignal::new_local(false);
        let _host = KeytipHost(Some(active), zgui::view::Children::from_view(()));
        let reg = KeytipRegistry::current().expect("keytip registry installed");
        assert_eq!(reg.held().get_untracked(), None);

        reg.set_held(Some(HeldModifier::Ctrl));
        assert_eq!(reg.held().get_untracked(), Some(HeldModifier::Ctrl));
        assert!(active.get_untracked());

        reg.stage(
            zgui::prelude::NodeRef::new(),
            Shortcut::parse("Ctrl+R").expect("Ctrl+R"),
            HintPlacement::Corner,
            Signal::stored_local(true),
        );

        assert!(scope_allows(&[], None));
        let modal = ModalRegistration::new();
        modal.set_open(true);
        assert!(!reg.is_scope_active(None));
        assert!(reg.is_scope_active(Some(modal.id.0)));
        modal.set_open(false);
        assert!(reg.is_scope_active(None));

        let child = scope.owner().child();
        let child_scope_id =
            child.with(|| crate::ui::feedback::dialog::DialogScope::enter().id().0);
        assert!(!reg.is_scope_active(None));
        assert!(reg.is_scope_active(Some(child_scope_id)));
        child.cleanup();
        assert!(reg.is_scope_active(None));

        reg.release();
        assert_eq!(reg.held().get_untracked(), None);
        assert!(!active.get_untracked());
    });
    scope.unmount();
}

#[test]
fn corner_trailing_trailing_before_and_bottom_leading_placements_avoid_collisions() {
    let content = window_content();

    // 1. Corner inside 32x32 icon button.
    let btn = icon_button(1064.0, 71.0);
    let corner_rects = label_rects(&[slot(btn, 20.0, 16.0, HintPlacement::Corner)], content);
    assert_clear_and_inside(&corner_rects, content);
    assert!(
        (corner_rects[0].origin.y.0 - (btn.origin.y.0 + EDGE_INSET)).abs() <= 1.0
            && ((corner_rects[0].origin.x.0 + corner_rects[0].size.width.0)
                - (btn.origin.x.0 + btn.size.width.0 - EDGE_INSET))
                .abs()
                <= 1.0
    );

    // 2. Trailing + TrailingBefore(reserved) + Corner close button on same row.
    let row = Rect::new(
        Point::new(CssPx(10.0), CssPx(65.0)),
        Size::new(CssPx(202.0), CssPx(44.0)),
    );
    let close = Rect::new(
        Point::new(CssPx(172.0), CssPx(71.0)),
        Size::new(CssPx(32.0), CssPx(32.0)),
    );
    let reserve = (row.origin.x.0 + row.size.width.0) - close.origin.x.0;
    let row_rects = label_rects(
        &[
            slot(close, 20.0, 16.0, HintPlacement::Corner),
            slot(row, 48.0, 16.0, HintPlacement::TrailingBefore(reserve)),
            slot(row, 24.0, 16.0, HintPlacement::TrailingBefore(reserve)),
        ],
        content,
    );
    assert_clear_and_inside(&row_rects, content);
    assert!(!rects_intersect(row_rects[1], close));
    assert!(!rects_intersect(row_rects[2], close));

    // 3. BottomLeadingCorner on collapsed row.
    let compact = Rect::new(
        Point::new(CssPx(24.0), CssPx(120.0)),
        Size::new(CssPx(38.0), CssPx(44.0)),
    );
    let bottom_rects = label_rects(
        &[slot(
            compact,
            18.0,
            16.0,
            HintPlacement::BottomLeadingCorner,
        )],
        content,
    );
    assert_clear_and_inside(&bottom_rects, content);
    assert!(rects_intersect(bottom_rects[0], compact));

    // 4. Dense overlapping targets never overlap or leave content.
    let dense: Vec<LabelSlot> = (0..18)
        .map(|_| slot(icon_button(300.0, 200.0), 38.0, 16.0, HintPlacement::Corner))
        .collect();
    let dense_rects = label_rects(&dense, content);
    assert_clear_and_inside(&dense_rects, content);
}

#[test]
fn rects_intersect_requires_positive_area_overlap() {
    let outer = Rect::new(
        Point::new(CssPx(0.0), CssPx(0.0)),
        Size::new(CssPx(10.0), CssPx(10.0)),
    );
    let zero_width_inside = Rect::new(
        Point::new(CssPx(5.0), CssPx(2.0)),
        Size::new(CssPx(0.0), CssPx(6.0)),
    );
    let touching_edge = Rect::new(
        Point::new(CssPx(10.0), CssPx(0.0)),
        Size::new(CssPx(10.0), CssPx(10.0)),
    );
    let overlapping = Rect::new(
        Point::new(CssPx(8.0), CssPx(8.0)),
        Size::new(CssPx(4.0), CssPx(4.0)),
    );
    assert!(!rects_intersect(zero_width_inside, outer));
    assert!(!rects_intersect(outer, zero_width_inside));
    assert!(!rects_intersect(outer, touching_edge));
    assert!(rects_intersect(outer, overlapping));
}

#[test]
fn two_keytip_hosts_isolate_modal_scopes_even_when_second_host_mounts_while_first_has_modal() {
    use super::has_active_modal_scope;

    install().ok();
    let root = Mounted::new();
    root.with(|| {
        let host1_owner = root.owner().child();
        let (reg1, modal_owner) = host1_owner.with(|| {
            let _host1 = KeytipHost(None, zgui::view::Children::from_view(()));
            let reg1 = KeytipRegistry::current().expect("host 1 registry");
            let modal_owner = host1_owner.child();
            modal_owner.with(|| {
                let _scope = crate::ui::feedback::dialog::DialogScope::enter();
            });
            (reg1, modal_owner)
        });

        assert!(
            !reg1.is_scope_active(None),
            "host 1 background hints must be suppressed while host 1 modal is open"
        );
        assert!(host1_owner.with(has_active_modal_scope));

        // Mount a second KeytipHost while host 1's modal is still active: host 2 must start with
        // an empty modal stack and never inherit host 1's modal ID!
        let host2_owner = root.owner().child();
        let reg2 = host2_owner.with(|| {
            let _host2 = KeytipHost(None, zgui::view::Children::from_view(()));
            KeytipRegistry::current().expect("host 2 registry")
        });

        assert!(
            reg2.is_scope_active(None),
            "host 2 must NOT inherit host 1's active modal scope"
        );
        assert!(
            !host2_owner.with(has_active_modal_scope),
            "has_active_modal_scope() inside host 2 must be false while only host 1 has a modal"
        );

        // Cleaning up host 1's modal restores host 1 without disturbing host 2.
        modal_owner.cleanup();
        assert!(reg1.is_scope_active(None));
        assert!(reg2.is_scope_active(None));

        host2_owner.with(crate::ui::feedback::dialog::DialogScope::enter);
        host1_owner.cleanup();
        assert!(
            has_active_modal_scope(),
            "the surviving registration owns its open modal"
        );
        host2_owner.cleanup();
        assert!(!has_active_modal_scope());
    });
    root.unmount();
}

mod live_tracking {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use zgui::app::Fonts;
    use zgui::geom::{DevicePx, Size};
    use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
    use zgui::prelude::*;
    use zgui::reactive::{LocalStorage, RwSignal, flush};
    use zgui::view;
    use zgui::vocab::{KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, Timestamp};
    use zgui_platform_headless::Harness;

    use super::super::{EDGE_INSET, KeytipHostProps, KeytipRegistry, anchor};
    use crate::app::{Gds, test_support::noop_renderer};
    use crate::service::task_manager::Scope;
    use crate::ui::shortcut::Shortcut;

    #[test]
    fn standalone_windows_isolate_modal_status_and_input_modality_across_close() {
        use super::super::has_active_modal_scope;
        use crate::ui::dialog::DialogScope;
        use crate::ui::region::{RegionProps, use_keyboard_modality};
        use std::cell::OnceCell;

        struct WindowProbe {
            owner: Owner,
            window: WindowHandle,
            modal: RwSignal<bool, LocalStorage>,
            keyboard: Signal<bool, LocalStorage>,
        }

        fn content(probe: Rc<OnceCell<WindowProbe>>) -> impl IntoView {
            let node = NodeRef::new();
            let modal = RwSignal::new_local(false);
            let _ = probe.set(WindowProbe {
                owner: Owner::current().expect("window owner"),
                window: use_window(),
                modal,
                keyboard: use_keyboard_modality(node),
            });
            view! {
                KeytipHost {
                    {{
                        let _scope = DialogScope::use_open(modal.into());
                        view! { Region(node_ref = node) { text { "Region" } } }
                    }}
                }
            }
        }

        let a = Rc::new(OnceCell::<WindowProbe>::new());
        let b = Rc::new(OnceCell::<WindowProbe>::new());
        let first = a.clone();
        let second = b.clone();
        let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
            let mut harness = Harness::new(handler);
            harness.settle(4);
            let a = a.get().expect("first window");
            let b = b.get().expect("second window");
            a.modal.set(true);
            harness.settle(4);
            assert!(a.owner.with(has_active_modal_scope));
            assert!(!b.owner.with(has_active_modal_scope));
            assert!(!has_active_modal_scope(), "two windows are ambiguous");
            let first = harness
                .platform()
                .offscreens()
                .into_iter()
                .find(|s| s.title() == "A")
                .expect("first surface");
            harness.deliver(
                first.id(),
                SurfaceEvent::Key {
                    state: KeyState::Pressed,
                    event: KeyEvent::named(NamedKey::Tab, PhysicalKey::Code(KeyCode::Tab)),
                    modifiers: Modifiers::NONE,
                    timestamp: Timestamp::ORIGIN,
                },
            );
            harness.settle(4);
            assert!(a.keyboard.get_untracked());
            assert!(!b.keyboard.get_untracked());
            a.window.close();
            harness.settle(4);
            assert!(!has_active_modal_scope(), "closing A releases its modal");
            b.modal.set(true);
            harness.settle(4);
            assert!(
                has_active_modal_scope(),
                "the single remaining window owns an open modal"
            );
            assert!(b.owner.with(has_active_modal_scope));
            harness.deliver_to_first(SurfaceEvent::Key {
                state: KeyState::Pressed,
                event: KeyEvent::named(NamedKey::Tab, PhysicalKey::Code(KeyCode::Tab)),
                modifiers: Modifiers::NONE,
                timestamp: Timestamp::ORIGIN,
            });
            harness.settle(4);
            assert!(b.keyboard.get_untracked());
            harness.shut_down();
            Ok(())
        };
        zgui::app()
            .without_primary_window()
            .with_exit_policy(ExitPolicy::Explicit)
            .with_renderer(Box::new(noop_renderer))
            .with_context(move || {
                let first = first.clone();
                use_windows().open(WindowOptions::default().with_title("A"), move || {
                    content(first.clone())
                });
                let second = second.clone();
                use_windows().open(WindowOptions::default().with_title("B"), move || {
                    content(second.clone())
                });
            })
            .run_on(driver, || ())
            .expect("drive standalone windows");
    }

    #[test]
    fn keytip_host_idles_when_released_skips_offscreen_and_tracks_onscreen_targets() {
        let target_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
        let offscreen_x_slot: Rc<RefCell<Option<RwSignal<f32, LocalStorage>>>> =
            Rc::new(RefCell::new(None));
        let reg_slot: Rc<RefCell<Option<KeytipRegistry>>> = Rc::new(RefCell::new(None));

        let target_driver = Rc::clone(&target_slot);
        let offscreen_x_driver = Rc::clone(&offscreen_x_slot);
        let reg_driver = Rc::clone(&reg_slot);

        let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
            let mut harness = Harness::new(handler);
            harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
                DevicePx(640.0),
                DevicePx(240.0),
            )));
            harness.settle(16);

            // Idle when no modifier is held.
            harness.reset_counts();
            assert_eq!(
                harness.run_for(Duration::from_millis(200), Duration::from_millis(16)),
                0
            );

            let target_ref = target_driver.borrow().expect("target ref");
            let offscreen_x = offscreen_x_driver.borrow().expect("offscreen x");
            let reg = reg_driver.borrow().expect("registry");
            let badge_for = |label_str: &str| -> NodeRef {
                reg.hints
                    .get_untracked()
                    .into_iter()
                    .find(|h| {
                        h.shortcut
                            .compact_label(crate::ui::shortcut::HeldModifier::Ctrl)
                            == Some(label_str.to_owned())
                    })
                    .expect("staged hint")
                    .badge_ref
            };

            // Hold Ctrl -> onscreen badge mounts near target right edge; offscreen badge stays hidden.
            harness.deliver_to_first(SurfaceEvent::Key {
                state: KeyState::Pressed,
                event: KeyEvent::named(NamedKey::Control, PhysicalKey::Code(KeyCode::ControlLeft)),
                modifiers: Modifiers::CONTROL,
                timestamp: Timestamp::from_origin(Duration::from_millis(200)),
            });
            harness.settle(8);
            let badge_i = badge_for("I");
            let badge_o = badge_for("O");
            let scale = target_ref.scale().max(1.0);
            let ctrl_b = target_ref.window_bounds().expect("target bounds");
            let badge_b = badge_i.window_bounds().expect("badge bounds");
            let expected_right = (ctrl_b.origin.x.0 + ctrl_b.size.width.0) / scale - EDGE_INSET;
            let actual_right = (badge_b.origin.x.0 + badge_b.size.width.0) / scale;
            assert!((actual_right - expected_right).abs() <= 1.5);
            assert!(badge_o.window_bounds().is_none());

            // Move offscreen target onscreen -> badge mounts.
            offscreen_x.set(120.0);
            flush();
            harness.run_for(Duration::from_millis(32), Duration::from_millis(16));
            assert!(badge_o.window_bounds().is_some());

            // Release Ctrl -> unmounts badges and parks idle with zero extra frames.
            harness.deliver_to_first(SurfaceEvent::Key {
                state: KeyState::Released,
                event: KeyEvent::named(NamedKey::Control, PhysicalKey::Code(KeyCode::ControlLeft)),
                modifiers: Modifiers::NONE,
                timestamp: Timestamp::from_origin(Duration::from_millis(500)),
            });
            harness.settle(8);
            assert!(badge_i.window_bounds().is_none());
            harness.reset_counts();
            assert_eq!(
                harness.run_for(Duration::from_secs(2), Duration::from_millis(16)),
                0
            );
            assert_eq!(harness.parked_deadline(), None);

            harness.shut_down();
            Ok(())
        };

        zgui::app()
            .with_fonts(Fonts::shipped_only())
            .with_renderer(Box::new(noop_renderer))
            .with_size(640.0, 240.0)
            .run_on(driver, move || {
                let _gds = Gds::install(Scope::default());
                let target_ref = NodeRef::new();
                let offscreen_ref = NodeRef::new();
                let offscreen_x = RwSignal::new_local(-200.0_f32);
                *target_slot.borrow_mut() = Some(target_ref);
                *offscreen_x_slot.borrow_mut() = Some(offscreen_x);
                let reg_slot = Rc::clone(&reg_slot);
                view! {
                    KeytipHost {
                        {{
                            *reg_slot.borrow_mut() = KeytipRegistry::current();
                            anchor(target_ref, Shortcut::parse("Ctrl+I").expect("Ctrl+I"));
                            anchor(offscreen_ref, Shortcut::parse("Ctrl+O").expect("Ctrl+O"));
                            view! {
                                box(style:position = "relative", style:width = "640px", style:height = "240px") {
                                    box(
                                        node_ref = target_ref,
                                        style:position = "absolute",
                                        style:top = "24px",
                                        style:left = "40px",
                                        style:width = "32px",
                                        style:height = "32px",
                                    ) {}
                                    box(
                                        node_ref = offscreen_ref,
                                        style:position = "absolute",
                                        style:top = "96px",
                                        style:left = move || Some(format!("{:.1}px", offscreen_x.get())),
                                        style:width = "32px",
                                        style:height = "32px",
                                    ) {}
                                }
                            }
                        }}
                    }
                }
            })
            .expect("keytip host headless test ran");
    }
}
