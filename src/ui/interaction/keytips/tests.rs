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
    use std::collections::HashMap;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Duration;

    use zgui::app::Fonts;
    use zgui::atlas::{SinkError, TextureFormat, TextureId, TextureSink};
    use zgui::geom::{Device, DevicePx, Rect, Size};
    use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
    use zgui::prelude::*;
    use zgui::reactive::{LocalStorage, RwSignal, flush};
    use zgui::render::{
        ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
        Renderer, TextureHandle,
    };
    use zgui::runtime::AppError;
    use zgui::view;
    use zgui::vocab::{
        KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, Role, Timestamp,
    };
    use zgui_platform_headless::Harness;

    use super::super::{EDGE_INSET, KeytipHostProps, KeytipRegistry, anchor};
    use crate::app::Gds;
    use crate::appearance::motion::{WORKSPACE_DURATION_MS, use_transition};
    use crate::service::task_manager::Scope;
    use crate::ui::shortcut::Shortcut;

    struct NoopSink;

    impl TextureSink for NoopSink {
        fn create_texture(
            &mut self,
            _: TextureId,
            _: Size<i32, Device>,
            _: TextureFormat,
        ) -> Result<(), SinkError> {
            Ok(())
        }

        fn write_texture(
            &mut self,
            _: TextureId,
            _: Rect<i32, Device>,
            _: TextureFormat,
            _: &[u8],
        ) -> Result<(), SinkError> {
            Ok(())
        }

        fn destroy_texture(&mut self, _: TextureId) {}
    }

    struct NoopRenderer {
        target: Option<RenderTarget>,
        sink: NoopSink,
    }

    impl Renderer for NoopRenderer {
        fn capabilities(&self) -> RenderCapabilities {
            RenderCapabilities::MINIMAL
        }

        fn configure(&mut self, target: RenderTarget) {
            self.target = Some(target);
        }

        fn target(&self) -> Option<RenderTarget> {
            self.target
        }

        fn draw(&mut self, _: &zgui::scene::Scene, _: &zgui::bits::DamageSet) -> FrameOutcome {
            FrameOutcome::Presented(FrameStats::default())
        }

        fn register_external(&mut self, _: ExternalTexture) -> TextureHandle {
            TextureHandle(1)
        }

        fn release_external(&mut self, _: TextureHandle) {}

        fn memory(&self) -> MemoryReport {
            MemoryReport::ZERO
        }

        fn texture_sink(&mut self) -> &mut dyn TextureSink {
            &mut self.sink
        }
    }

    fn noop_renderer(
        _: &Arc<dyn Surface>,
        target: RenderTarget,
    ) -> Result<Box<dyn Renderer>, AppError> {
        Ok(Box::new(NoopRenderer {
            target: Some(target),
            sink: NoopSink,
        }))
    }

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

    #[derive(Clone, Debug)]
    struct A11yEntry {
        role: Role,
        label: Option<String>,
        bounds: Option<(f64, f64, f64, f64)>,
        tx: f64,
        children: Vec<String>,
    }

    struct A11yMirror {
        root: Option<String>,
        nodes: HashMap<String, A11yEntry>,
    }

    impl A11yMirror {
        fn new() -> Self {
            Self {
                root: None,
                nodes: HashMap::new(),
            }
        }

        fn sync(&mut self, surface: &zgui_platform_headless::OffscreenSurface) {
            for update in surface.take_a11y_log() {
                if let Some(tree) = update.tree {
                    self.root = Some(format!("{:?}", tree.root));
                }
                for (id, node) in update.nodes {
                    let tx = node.transform().map_or(0.0, |aff| aff.as_coeffs()[4]);
                    let bounds = node.bounds().map(|b| (b.x0, b.y0, b.x1, b.y1));
                    let children = node.children().iter().map(|c| format!("{c:?}")).collect();
                    self.nodes.insert(
                        format!("{id:?}"),
                        A11yEntry {
                            role: node.role(),
                            label: node.label().map(str::to_owned),
                            bounds,
                            tx,
                            children,
                        },
                    );
                }
            }
        }

        fn label_right_edge(&self, expected_label: &str) -> Option<f32> {
            let root_id = self.root.as_ref()?;
            Self::find_right_edge(&self.nodes, root_id, 0.0, expected_label)
        }

        fn find_right_edge(
            nodes: &HashMap<String, A11yEntry>,
            id: &str,
            accum_tx: f64,
            expected_label: &str,
        ) -> Option<f32> {
            let entry = nodes.get(id)?;
            let next_tx = accum_tx + entry.tx;
            if entry.role == Role::Label
                && entry.label.as_deref() == Some(expected_label)
                && let Some((_, _, x1, _)) = entry.bounds
            {
                return Some((next_tx + x1) as f32);
            }
            for child in &entry.children {
                if let Some(found) = Self::find_right_edge(nodes, child, next_tx, expected_label) {
                    return Some(found);
                }
            }
            None
        }
    }

    #[test]
    fn floating_keytip_badge_tracks_animated_target_every_frame_and_idles_on_release() {
        let x_slot: Rc<RefCell<Option<RwSignal<f32, LocalStorage>>>> = Rc::new(RefCell::new(None));
        let smooth_slot: Rc<RefCell<Option<RwSignal<f32, LocalStorage>>>> =
            Rc::new(RefCell::new(None));
        let target_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
        let smooth_target_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
        let reg_slot: Rc<RefCell<Option<KeytipRegistry>>> = Rc::new(RefCell::new(None));

        let x_driver = Rc::clone(&x_slot);
        let smooth_driver = Rc::clone(&smooth_slot);
        let target_driver = Rc::clone(&target_slot);
        let smooth_target_driver = Rc::clone(&smooth_target_slot);
        let reg_driver = Rc::clone(&reg_slot);

        let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
            let mut harness = Harness::new(handler);
            harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
                DevicePx(640.0),
                DevicePx(240.0),
            )));
            harness.settle(16);

            let surface = harness.platform().offscreens()[0].clone();
            let mut a11y = A11yMirror::new();
            a11y.sync(&surface);

            // 1. Idle when Ctrl/Alt is NOT held: zero request_frame callbacks and 0% CPU.
            harness.reset_counts();
            let idle_frames =
                harness.run_for(Duration::from_millis(200), Duration::from_millis(16));
            assert_eq!(
                idle_frames, 0,
                "KeytipHost must schedule zero frames when no modifier is held"
            );

            let x_sig = x_driver.borrow().expect("x signal");
            let smooth_sig = smooth_driver.borrow().expect("smooth signal");
            let target_ref = target_driver.borrow().expect("target ref");
            let smooth_target_ref = smooth_target_driver.borrow().expect("smooth target ref");
            let reg = reg_driver.borrow().expect("registry");

            let badge_ref_for = |label_str: &str| -> NodeRef {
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

            // 2. Hold Ctrl -> Frame 0 immediately places badge on X=40px without (0,0) flash.
            harness.deliver_to_first(SurfaceEvent::Key {
                state: KeyState::Pressed,
                event: KeyEvent::named(NamedKey::Control, PhysicalKey::Code(KeyCode::ControlLeft)),
                modifiers: Modifiers::CONTROL,
                timestamp: Timestamp::from_origin(Duration::from_millis(200)),
            });
            harness.settle(8);
            a11y.sync(&surface);

            let badge_i = badge_ref_for("I");
            let badge_b = badge_ref_for("B");

            let assert_locked = |ctrl: NodeRef,
                                 badge: NodeRef,
                                 a11y_tree: &A11yMirror,
                                 label_txt: &str,
                                 expected_ctrl_x: Option<f32>| {
                let scale = ctrl.scale().max(1.0);
                let ctrl_b = ctrl.window_bounds().expect("control bounds");
                let badge_b = badge.window_bounds().expect("badge bounds");
                let ctrl_x = ctrl_b.origin.x.0 / scale;
                let ctrl_right = (ctrl_b.origin.x.0 + ctrl_b.size.width.0) / scale;
                let badge_right = (badge_b.origin.x.0 + badge_b.size.width.0) / scale;
                if let Some(exp_x) = expected_ctrl_x {
                    assert!(
                        (ctrl_x - exp_x).abs() <= 0.5,
                        "expected control X={exp_x}, got {ctrl_x}"
                    );
                }
                let expected_badge_right = ctrl_right - EDGE_INSET;
                assert!(
                    (badge_right - expected_badge_right).abs() <= 1.5,
                    "badge '{label_txt}' window_bounds right={badge_right} lagged behind control right-inset={expected_badge_right}"
                );
                let a11y_right = a11y_tree
                    .label_right_edge(label_txt)
                    .expect("AT-SPI keytip label node");
                assert!(
                    (a11y_right - expected_badge_right).abs() <= 1.5,
                    "badge '{label_txt}' AT-SPI right={a11y_right} lagged behind control right-inset={expected_badge_right}"
                );
            };

            // Verify Frame 0 at X = 40px, then step across frames 40px -> 160px -> 320px!
            assert_locked(target_ref, badge_i, &a11y, "I", Some(40.0));

            for next_x in [160.0_f32, 320.0_f32] {
                x_sig.set(next_x);
                flush();
                harness.run_for(Duration::from_millis(16), Duration::from_millis(16));
                a11y.sync(&surface);
                assert_locked(target_ref, badge_i, &a11y, "I", Some(next_x));
            }

            // 3. Continuous 160ms `use_transition` animation (40px -> 320px) while Ctrl is held:
            //    verify badge stays locked onto the moving control on EVERY SINGLE 16ms frame!
            smooth_sig.set(320.0);
            flush();
            let mut prev_x = 40.0_f32;
            for step_idx in 0..12 {
                harness.run_for(Duration::from_millis(16), Duration::from_millis(16));
                a11y.sync(&surface);
                let cur_x = smooth_target_ref
                    .window_bounds()
                    .expect("smooth bounds")
                    .origin
                    .x
                    .0
                    / smooth_target_ref.scale().max(1.0);
                if step_idx == 0 {
                    assert!(
                        cur_x > prev_x + 5.0,
                        "first animation frame must advance immediately past {prev_x}, got {cur_x}"
                    );
                }
                assert!(cur_x >= prev_x - 0.1);
                prev_x = cur_x;
                assert_locked(smooth_target_ref, badge_b, &a11y, "B", None);
            }
            assert!((prev_x - 320.0).abs() <= 0.5);

            // 4. Release Ctrl -> immediately cancels pending FrameHandle and parks idle at 0% CPU.
            harness.deliver_to_first(SurfaceEvent::Key {
                state: KeyState::Released,
                event: KeyEvent::named(NamedKey::Control, PhysicalKey::Code(KeyCode::ControlLeft)),
                modifiers: Modifiers::NONE,
                timestamp: Timestamp::from_origin(Duration::from_millis(500)),
            });
            harness.settle(8);
            assert!(badge_i.window_bounds().is_none());
            harness.reset_counts();
            let post_release_frames =
                harness.run_for(Duration::from_secs(2), Duration::from_millis(16));
            assert_eq!(
                post_release_frames, 0,
                "releasing Ctrl must cancel FrameHandle immediately with zero extra frames"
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
                let x_sig = RwSignal::new_local(40.0_f32);
                let smooth_goal = RwSignal::new_local(40.0_f32);
                let smooth_x = use_transition(smooth_goal.into(), WORKSPACE_DURATION_MS);
                let target_ref = NodeRef::new();
                let smooth_target_ref = NodeRef::new();

                *x_slot.borrow_mut() = Some(x_sig);
                *smooth_slot.borrow_mut() = Some(smooth_goal);
                *target_slot.borrow_mut() = Some(target_ref);
                *smooth_target_slot.borrow_mut() = Some(smooth_target_ref);

                let reg_slot = Rc::clone(&reg_slot);
                view! {
                    KeytipHost {
                        {{
                            *reg_slot.borrow_mut() = KeytipRegistry::current();
                            anchor(target_ref, Shortcut::parse("Ctrl+I").expect("Ctrl+I"));
                            anchor(smooth_target_ref, Shortcut::parse("Ctrl+B").expect("Ctrl+B"));
                            view! {
                                box(style:position = "relative", style:width = "640px", style:height = "240px") {
                                    box(
                                        node_ref = target_ref,
                                        style:position = "absolute",
                                        style:top = "24px",
                                        style:left = move || Some(format!("{:.2}px", x_sig.get())),
                                        style:width = "32px",
                                        style:height = "32px",
                                    ) {}
                                    box(
                                        node_ref = smooth_target_ref,
                                        style:position = "absolute",
                                        style:top = "96px",
                                        style:left = move || Some(format!("{:.2}px", smooth_x.get())),
                                        style:width = "32px",
                                        style:height = "32px",
                                    ) {}
                                }
                            }
                        }}
                    }
                }
            })
            .expect("live keytip tracking headless test ran");
    }

    #[test]
    fn inline_suffix_first_frame_pushes_sibling_floating_keytip_and_skips_offscreen_targets() {
        use crate::ui::button::{ButtonProps, IconButtonProps};
        use crate::ui::icon::IconName;

        let btn_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
        let icon_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
        let offscreen_x_slot: Rc<RefCell<Option<RwSignal<f32, LocalStorage>>>> =
            Rc::new(RefCell::new(None));
        let reg_slot: Rc<RefCell<Option<KeytipRegistry>>> = Rc::new(RefCell::new(None));

        let btn_driver = Rc::clone(&btn_slot);
        let icon_driver = Rc::clone(&icon_slot);
        let offscreen_x_driver = Rc::clone(&offscreen_x_slot);
        let reg_driver = Rc::clone(&reg_slot);

        let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
            let mut harness = Harness::new(handler);
            harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
                DevicePx(480.0),
                DevicePx(160.0),
            )));
            harness.settle(16);
            harness.advance(Duration::from_millis(32));
            harness.settle(8);

            let btn_ref = btn_driver.borrow().expect("btn ref");
            let icon_ref = icon_driver.borrow().expect("icon ref");
            let offscreen_x = offscreen_x_driver.borrow().expect("offscreen x");
            let reg = reg_driver.borrow().expect("registry");

            let scale = btn_ref.scale().max(1.0);
            let initial_btn_w = btn_ref.window_bounds().expect("btn bounds").size.width.0 / scale;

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

            // Hold Ctrl: Frame 1 (16ms) must immediately expand KeytipSuffix past initial_btn_w
            // (zero 1-frame dead stall), and the sibling IconButton's floating 'I' badge must
            // follow IconButton's right edge on every single frame! Meanwhile offscreen 'O' at
            // x=-200px does not intersect window content and must not mount a visible badge.
            harness.deliver_to_first(SurfaceEvent::Key {
                state: KeyState::Pressed,
                event: KeyEvent::named(NamedKey::Control, PhysicalKey::Code(KeyCode::ControlLeft)),
                modifiers: Modifiers::CONTROL,
                timestamp: Timestamp::from_origin(Duration::from_millis(32)),
            });
            harness.settle(8);

            let badge_i = badge_for("I");
            let badge_o = badge_for("O");
            assert!(
                badge_o.window_bounds().is_none(),
                "offscreen target outside window content must not render a clamped keytip badge"
            );

            for frame_idx in 0..10 {
                harness.run_for(Duration::from_millis(16), Duration::from_millis(16));
                let cur_btn_w = btn_ref.window_bounds().expect("btn bounds").size.width.0 / scale;
                if frame_idx == 0 {
                    assert!(
                        cur_btn_w > initial_btn_w + 1.0,
                        "KeytipSuffix first frame must advance immediately past {initial_btn_w}, got {cur_btn_w}"
                    );
                }
                let icon_b = icon_ref.window_bounds().expect("icon bounds");
                let badge_b = badge_i.window_bounds().expect("badge I bounds");
                let icon_right = (icon_b.origin.x.0 + icon_b.size.width.0) / scale;
                let badge_right = (badge_b.origin.x.0 + badge_b.size.width.0) / scale;
                assert!(
                    (badge_right - (icon_right - EDGE_INSET)).abs() <= 1.5,
                    "frame {frame_idx}: sibling badge right={badge_right} lagged behind icon right-inset={}",
                    icon_right - EDGE_INSET
                );
            }

            // Bring 'O' back onscreen -> badge mounts and locks onto x=120px!
            offscreen_x.set(120.0);
            flush();
            harness.run_for(Duration::from_millis(16), Duration::from_millis(16));
            let badge_o_b = badge_o
                .window_bounds()
                .expect("onscreen target must render badge");
            let badge_o_right = (badge_o_b.origin.x.0 + badge_o_b.size.width.0) / scale;
            assert!(
                (badge_o_right - (120.0 + 32.0 - EDGE_INSET)).abs() <= 1.5,
                "restored onscreen badge right={badge_o_right}"
            );

            harness.shut_down();
            Ok(())
        };

        zgui::app()
            .with_fonts(Fonts::shipped_only())
            .with_renderer(Box::new(noop_renderer))
            .with_size(480.0, 160.0)
            .run_on(driver, move || {
                let _gds = Gds::install(Scope::default());
                let btn_ref = NodeRef::new();
                let icon_ref = NodeRef::new();
                let offscreen_ref = NodeRef::new();
                let offscreen_x = RwSignal::new_local(-200.0_f32);

                *btn_slot.borrow_mut() = Some(btn_ref);
                *icon_slot.borrow_mut() = Some(icon_ref);
                *offscreen_x_slot.borrow_mut() = Some(offscreen_x);

                let reg_slot = Rc::clone(&reg_slot);
                view! {
                    KeytipHost {
                        {{
                            *reg_slot.borrow_mut() = KeytipRegistry::current();
                            anchor(offscreen_ref, Shortcut::parse("Ctrl+O").expect("Ctrl+O"));
                            view! {
                                box(style:position = "relative", style:width = "480px", style:height = "160px") {
                                    row(style:gap = "8px", style:align-items = "center") {
                                        Button(
                                            node_ref = btn_ref,
                                            shortcut = Shortcut::parse("Ctrl+R").expect("Ctrl+R"),
                                        ) { "Run" }
                                        IconButton(
                                            node_ref = icon_ref,
                                            icon = IconName::Info,
                                            label = "Details",
                                            shortcut = Shortcut::parse("Ctrl+I").expect("Ctrl+I"),
                                        )
                                    }
                                    box(
                                        node_ref = offscreen_ref,
                                        style:position = "absolute",
                                        style:top = "80px",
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
            .expect("inline suffix + offscreen clipping test ran");
    }
}
