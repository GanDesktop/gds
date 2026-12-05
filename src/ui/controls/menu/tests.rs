use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use zgui::app::Fonts;
use zgui::atlas::{MemorySink, TextureSink};
use zgui::bits::DamageSet;
use zgui::geom::{Css, CssPx, DevicePx, Point, Size};
use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
use zgui::prelude::*;
use zgui::reactive::{RwSignal, UnsyncCallback, flush};
use zgui::render::{
    ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
    Renderer, TextureHandle,
};
use zgui::runtime::AppError;
use zgui::scene::Scene;
use zgui::view;
use zgui::view::current_host;
use zgui::vocab::{
    KeyCode, KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, PointerAction, PointerButton,
    PointerEvent, Role, Timestamp,
};
use zgui_platform_headless::{Harness, OffscreenSurface};

use super::{ContextMenuHostProps, MenuModel, PointMenuProps, PopupMenuProps, render_entries};
use crate::app::Gds;
use crate::service::task_manager::Scope;
use crate::ui::Shortcut;
use crate::ui::icon::IconName;

#[derive(Default)]
struct NoopRenderer {
    atlas: MemorySink,
    target: Option<RenderTarget>,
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

    fn register_external(&mut self, _: ExternalTexture) -> TextureHandle {
        TextureHandle(0)
    }

    fn release_external(&mut self, _: TextureHandle) {}

    fn memory(&self) -> MemoryReport {
        MemoryReport::default()
    }

    fn draw(&mut self, _: &Scene, _: &DamageSet) -> FrameOutcome {
        FrameOutcome::Presented(FrameStats::default())
    }

    fn texture_sink(&mut self) -> &mut dyn TextureSink {
        &mut self.atlas
    }
}

fn noop_renderer(
    _: &Arc<dyn Surface>,
    target: RenderTarget,
) -> Result<Box<dyn Renderer>, AppError> {
    let mut renderer = NoopRenderer::default();
    renderer.configure(target);
    Ok(Box::new(renderer))
}

fn live_menu_heights(surface: &OffscreenSurface) -> Vec<f64> {
    let mut nodes = HashMap::new();
    let mut root = None;
    for update in surface.a11y_log() {
        if let Some(tree) = update.tree {
            root = Some(tree.root);
        }
        for (id, node) in update.nodes {
            nodes.insert(id, node);
        }
    }
    let Some(root_id) = root else {
        return Vec::new();
    };
    let mut stack = vec![root_id];
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = nodes.get(&id) else {
            continue;
        };
        if node.role() == Role::Menu
            && let Some(rect) = node.bounds()
        {
            out.push(rect.y1 - rect.y0);
        }
        for &child in node.children().iter().rev() {
            stack.push(child);
        }
    }
    out
}

#[test]
fn context_menu_expands_beyond_compact_dropdown_cap_at_large_font_sizes() {
    let popup_open_slot: Rc<RefCell<Option<RwSignal<bool, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let slot_view = Rc::clone(&popup_open_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let offscreen = harness
            .platform()
            .offscreens()
            .first()
            .cloned()
            .expect("offscreen surface");
        offscreen.set_a11y_listener(true);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(1024.0),
            DevicePx(800.0),
        )));
        harness.settle(12);

        // 1. Right-click at (120, 48) to open a 30-item ContextMenuHost (~920px uncapped at 16px font):
        // must expand well past 360px/440px AND cap cleanly to Popper/window available height (<= 782px).
        let pos = Point::new(CssPx(120.0), CssPx(48.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(pos).with_button(PointerButton::Secondary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(pos).with_button(PointerButton::Secondary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);

        let ctx_heights = live_menu_heights(&offscreen);
        assert!(
            ctx_heights
                .iter()
                .any(|h| *h > 700.0 && *h <= 800.0 - 18.0 + 0.5),
            "expected 30-item ContextMenuHost bounded by available height (> 700px and <= 782px), got {ctx_heights:?}"
        );

        // Dismiss context menu and open 20-item compact PopupMenu: must stay capped at <= 360px.
        let dismiss_pos = Point::new(CssPx(900.0), CssPx(700.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(dismiss_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(dismiss_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(12);

        let popup_open = popup_open_slot.borrow().expect("popup signal");
        popup_open.set(true);
        flush();
        harness.settle(16);

        let popup_heights = live_menu_heights(&offscreen);
        assert!(
            popup_heights.iter().any(|h| (*h - 360.0).abs() <= 1.5),
            "expected 20-item compact PopupMenu capped at 360px, got {popup_heights:?}"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(1024.0, 800.0)
        .run_on(driver, move || {
            let app = Gds::install(Scope::default());
            app.appearance().motion().set_enabled(false);
            let typo = crate::appearance::typography::Preferences {
                size: 16.0,
                ..Default::default()
            };
            app.appearance()
                .typography()
                .apply(&typo)
                .expect("16px typography");
            let _ = app.appearance().install_window_sheet();

            let popup_open = RwSignal::new_local(false);
            *slot_view.borrow_mut() = Some(popup_open);

            let build_ctx = Rc::new(|| {
                let mut m = MenuModel::new();
                for idx in 1..=30 {
                    m.item(
                        format!("Context action {idx}"),
                        Some(IconName::Folder),
                        Shortcut::parse("Ctrl+N"),
                        false,
                        false,
                        UnsyncCallback::new(|()| {}),
                    );
                    if idx == 5 || idx == 11 {
                        m.separator();
                    }
                }
                m
            });

            let mut popup_model = MenuModel::new();
            for idx in 1..=20 {
                popup_model.item(
                    format!("Dropdown option {idx}"),
                    Some(IconName::Folder),
                    Shortcut::parse("Ctrl+N"),
                    false,
                    false,
                    UnsyncCallback::new(|()| {}),
                );
            }
            let popup_sig = Signal::stored_local(popup_model);

            view! {
                column(style:width = "100%", style:height = "100%") {
                    row(style:height = "40px") {
                        PopupMenu(
                            open = popup_open,
                            model = popup_sig,
                            trigger = || AnyView::new(view! { text { "Open dropdown" } })
                        )
                    }
                    ContextMenuHost(model = build_ctx) {
                        box(style:width = "600px", style:height = "500px") {
                            text { "Target area" }
                        }
                    }
                }
            }
        })
        .expect("menu height harness");
}

fn live_menu_item_rects(surface: &OffscreenSurface) -> Vec<(f64, f64, f64, f64)> {
    let mut nodes = HashMap::new();
    let mut root = None;
    for update in surface.a11y_log() {
        if let Some(tree) = update.tree {
            root = Some(tree.root);
        }
        for (id, node) in update.nodes {
            nodes.insert(id, node);
        }
    }
    let Some(root_id) = root else {
        return Vec::new();
    };
    let mut stack = vec![root_id];
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = nodes.get(&id) else {
            continue;
        };
        if node.role() == Role::MenuItem
            && let Some(rect) = node.bounds()
        {
            out.push((rect.x0, rect.y0, rect.x1, rect.y1));
        }
        for &child in node.children().iter().rev() {
            stack.push(child);
        }
    }
    out
}

fn send_named_key(harness: &mut Harness<Box<dyn AppHandler>>, key: NamedKey, code: KeyCode) {
    let event = KeyEvent::named(key, PhysicalKey::Code(code));
    harness.deliver_to_first(SurfaceEvent::Key {
        state: KeyState::Pressed,
        event: event.clone(),
        modifiers: Modifiers::NONE,
        timestamp: Timestamp::ORIGIN,
    });
    harness.deliver_to_first(SurfaceEvent::Key {
        state: KeyState::Released,
        event,
        modifiers: Modifiers::NONE,
        timestamp: Timestamp::ORIGIN,
    });
    harness.settle(8);
}

#[test]
fn menu_opens_without_highlighting_first_item_until_keyboard_or_hover() {
    let selected: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
    let selected_view = Rc::clone(&selected);
    let focus_slot: Rc<RefCell<Option<Signal<Option<NodeId>, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let focus_slot_view = Rc::clone(&focus_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let offscreen = harness
            .platform()
            .offscreens()
            .first()
            .cloned()
            .expect("offscreen surface");
        offscreen.set_a11y_listener(true);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(800.0),
            DevicePx(600.0),
        )));
        harness.settle(12);

        let host_focus = focus_slot.borrow().expect("host focus signal");

        // 1. Right-click near bottom of window (menu flips upward above pointer, just like
        // right-clicking a bottom row in Files). Focus must enter `MenuFocusPark` — NOT item 0!
        let open_pos = Point::new(CssPx(160.0), CssPx(540.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(open_pos).with_button(PointerButton::Secondary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(open_pos).with_button(PointerButton::Secondary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);

        let items = live_menu_item_rects(&offscreen);
        assert_eq!(items.len(), 3, "expected 3 menu items");
        let initial_focus = host_focus.get_untracked().expect("menu park focused");

        // Pressing Enter while no item is highlighted must NOT activate item 0 ("Open").
        send_named_key(&mut harness, NamedKey::Enter, KeyCode::Enter);
        assert_eq!(
            selected.get(),
            None,
            "opening context menu must not pre-highlight/focus item 0"
        );

        // 2. First ArrowDown highlights item 0 ("Open"); second ArrowDown moves to item 1.
        send_named_key(&mut harness, NamedKey::ArrowDown, KeyCode::ArrowDown);
        let item0_focus = host_focus.get_untracked().expect("item 0 focused");
        assert_ne!(
            item0_focus, initial_focus,
            "ArrowDown must move focus from neutral park onto item 0"
        );
        send_named_key(&mut harness, NamedKey::ArrowDown, KeyCode::ArrowDown);
        let item1_focus = host_focus.get_untracked().expect("item 1 focused");
        assert_ne!(
            item1_focus, item0_focus,
            "second ArrowDown must advance from item 0 to item 1"
        );

        // 3. Close with Escape, reopen near top (160, 80) so menu opens downward from (160, 80),
        // hover item 2 ("Copy"), then slide pointer onto separator between item 1 and item 2:
        // highlight clears back to `MenuFocusPark`, AND ArrowDown from there still works!
        send_named_key(&mut harness, NamedKey::Escape, KeyCode::Escape);
        let top_pos = Point::new(CssPx(160.0), CssPx(80.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(top_pos).with_button(PointerButton::Secondary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(top_pos).with_button(PointerButton::Secondary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);

        let items = live_menu_item_rects(&offscreen);
        assert_eq!(items.len(), 3);
        let park_top = host_focus.get_untracked().expect("menu park focused");
        let h0 = (items[0].3 - items[0].1) as f32;
        let h1 = (items[1].3 - items[1].1) as f32;
        let h2 = (items[2].3 - items[2].1) as f32;
        let item2_center = Point::new(
            CssPx(160.0 + 60.0),
            CssPx(80.0 + 5.0 + h0 + h1 + 9.0 + h2 * 0.5),
        );
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(item2_center),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(8);
        let item2_focus = host_focus.get_untracked().expect("item 2 focused");
        assert_ne!(item2_focus, park_top, "hovering item 2 must focus item 2");

        let separator_pos = Point::new(CssPx(160.0 + 60.0), CssPx(80.0 + 5.0 + h0 + h1 + 4.5));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(separator_pos),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(8);
        assert_eq!(
            host_focus.get_untracked(),
            Some(park_top),
            "leaving item onto separator must return focus to MenuFocusPark"
        );

        // ArrowDown after defocusing onto separator highlights item 0, and Enter selects it!
        send_named_key(&mut harness, NamedKey::ArrowDown, KeyCode::ArrowDown);
        let reopened_item0 = host_focus.get_untracked().expect("item 0 focused");
        assert_ne!(reopened_item0, park_top);
        assert_ne!(reopened_item0, item2_focus);
        send_named_key(&mut harness, NamedKey::Enter, KeyCode::Enter);
        assert_eq!(
            selected.get(),
            Some(0),
            "Enter after ArrowDown must select item 0 ('Open')"
        );

        // 4. Reopen menu and press ArrowUp: must highlight last item (item 2).
        selected.set(None);
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(open_pos).with_button(PointerButton::Secondary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(open_pos).with_button(PointerButton::Secondary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);
        send_named_key(&mut harness, NamedKey::ArrowUp, KeyCode::ArrowUp);
        send_named_key(&mut harness, NamedKey::Enter, KeyCode::Enter);
        assert_eq!(
            selected.get(),
            Some(2),
            "ArrowUp from neutral open state must highlight the last item"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(800.0, 600.0)
        .run_on(driver, move || {
            let app = Gds::install(Scope::default());
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            *focus_slot_view.borrow_mut() = current_host().map(|h| h.focused());

            let selected_ctx = Rc::clone(&selected_view);
            let build_ctx = Rc::new(move || {
                let mut m = MenuModel::new();
                let s0 = Rc::clone(&selected_ctx);
                m.item(
                    "Open",
                    Some(IconName::Folder),
                    Shortcut::parse("Enter"),
                    false,
                    false,
                    UnsyncCallback::new(move |()| s0.set(Some(0))),
                );
                let s1 = Rc::clone(&selected_ctx);
                m.item(
                    "Open with...",
                    Some(IconName::Folder),
                    None,
                    false,
                    false,
                    UnsyncCallback::new(move |()| s1.set(Some(1))),
                );
                m.separator();
                let s2 = Rc::clone(&selected_ctx);
                m.item(
                    "Copy",
                    Some(IconName::Copy),
                    Shortcut::parse("Ctrl+C"),
                    false,
                    false,
                    UnsyncCallback::new(move |()| s2.set(Some(2))),
                );
                m
            });

            view! {
                column(style:width = "100%", style:height = "100%") {
                    ContextMenuHost(model = build_ctx) {
                        box(style:width = "800px", style:height = "600px") {
                            text { "Target area" }
                        }
                    }
                }
            }
        })
        .expect("menu initial focus harness");
}

fn live_role_window_rects(
    surface: &OffscreenSurface,
    target_role: Role,
) -> Vec<(f64, f64, f64, f64)> {
    let mut nodes = HashMap::new();
    let mut root = None;
    for update in surface.a11y_log() {
        if let Some(tree) = update.tree {
            root = Some(tree.root);
        }
        for (id, node) in update.nodes {
            nodes.insert(id, node);
        }
    }
    let Some(root_id) = root else {
        return Vec::new();
    };
    let mut stack = vec![(root_id, 0.0_f64, 0.0_f64)];
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    while let Some((id, acc_x, acc_y)) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = nodes.get(&id) else {
            continue;
        };
        let (tx, ty) = node.transform().map_or((0.0, 0.0), |aff| {
            let coeffs = aff.as_coeffs();
            (coeffs[4], coeffs[5])
        });
        let next_x = acc_x + tx;
        let next_y = acc_y + ty;
        if node.role() == target_role
            && let Some(rect) = node.bounds()
        {
            out.push((
                next_x + rect.x0,
                next_y + rect.y0,
                next_x + rect.x1,
                next_y + rect.y1,
            ));
        }
        for &child in node.children().iter().rev() {
            stack.push((child, next_x, next_y));
        }
    }
    out
}

fn live_menu_item_window_rects(surface: &OffscreenSurface) -> Vec<(f64, f64, f64, f64)> {
    live_role_window_rects(surface, Role::MenuItem)
}

#[test]
fn point_menu_anchors_at_point_selects_items_and_dismisses_on_escape() {
    let selected = Rc::new(Cell::new(false));
    let selected_view = Rc::clone(&selected);
    let position_slot: Rc<RefCell<Option<RwSignal<Option<Point<CssPx, Css>>, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let position_view = Rc::clone(&position_slot);
    let anchor = Point::new(CssPx(120.0), CssPx(100.0));

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let offscreen = harness
            .platform()
            .offscreens()
            .first()
            .cloned()
            .expect("offscreen surface");
        offscreen.set_a11y_listener(true);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(640.0),
            DevicePx(480.0),
        )));
        harness.settle(12);

        let position = position_slot.borrow().expect("point menu position signal");
        assert_eq!(position.get_untracked(), Some(anchor));
        let items = live_menu_item_window_rects(&offscreen);
        assert_eq!(items.len(), 2, "PointMenu must render its items");
        assert!(
            items[0].0 >= 110.0 && items[0].1 >= 90.0,
            "PointMenu items must anchor near requested (120, 100), got {:?}",
            items[0]
        );

        send_named_key(&mut harness, NamedKey::ArrowDown, KeyCode::ArrowDown);
        send_named_key(&mut harness, NamedKey::Enter, KeyCode::Enter);
        assert!(selected.get(), "Enter must activate PointMenu item");
        assert!(
            position.get_untracked().is_none(),
            "selecting item must close PointMenu"
        );

        // Reopen and dismiss via Escape.
        position.set(Some(anchor));
        flush();
        harness.settle(12);
        send_named_key(&mut harness, NamedKey::Escape, KeyCode::Escape);
        assert!(
            position.get_untracked().is_none(),
            "Escape must dismiss PointMenu"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(640.0, 480.0)
        .run_on(driver, move || {
            let app = Gds::install(Scope::default());
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();

            let position = RwSignal::new_local(Some(anchor));
            *position_view.borrow_mut() = Some(position);

            let mut model = MenuModel::new();
            let chosen = Rc::clone(&selected_view);
            model.item(
                "Rename",
                Some(IconName::Pencil),
                Shortcut::parse("F2"),
                false,
                false,
                UnsyncCallback::new(move |()| chosen.set(true)),
            );
            model.item(
                "Delete",
                Some(IconName::Trash),
                None,
                false,
                true,
                UnsyncCallback::new(|()| {}),
            );
            let entries = model.entries;

            view! {
                box(style:width = "100%", style:height = "100%") {
                    PointMenu(position = position) {
                        {render_entries(entries.clone())}
                    }
                }
            }
        })
        .expect("PointMenu headless test ran");
}

fn assert_exiting_menu_stays_near(
    harness: &mut Harness<Box<dyn AppHandler>>,
    surface: &OffscreenSurface,
    step_ms: u64,
    expected: (f64, f64, f64, f64),
) {
    harness.advance(Duration::from_millis(step_ms));
    harness.pump();
    let menus = live_role_window_rects(surface, Role::Menu);
    assert_eq!(
        menus.len(),
        1,
        "exiting PointMenu should remain mounted during exit animation"
    );
    let actual = menus[0];
    assert!(
        (actual.0 - expected.0).abs() <= 20.0 && (actual.1 - expected.1).abs() <= 20.0,
        "exiting PointMenu must remain near open origin ({:.1}, {:.1}), jumped to ({:.1}, {:.1})",
        expected.0,
        expected.1,
        actual.0,
        actual.1
    );
}

#[test]
fn point_menu_retains_anchor_position_during_exit_animation() {
    let position_slot: Rc<RefCell<Option<RwSignal<Option<Point<CssPx, Css>>, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let position_view = Rc::clone(&position_slot);
    let first_anchor = Point::new(CssPx(240.0), CssPx(180.0));
    let second_anchor = Point::new(CssPx(420.0), CssPx(260.0));

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        let offscreen = harness
            .platform()
            .offscreens()
            .first()
            .cloned()
            .expect("offscreen surface");
        offscreen.set_a11y_listener(true);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(800.0),
            DevicePx(600.0),
        )));
        harness.advance(Duration::from_millis(240));
        harness.settle(16);

        let position = position_slot.borrow().expect("point menu position signal");
        let open_menus = live_role_window_rects(&offscreen, Role::Menu);
        assert_eq!(open_menus.len(), 1, "PointMenu must mount one menu surface");
        let open_rect = open_menus[0];
        assert!(
            open_rect.0 >= 230.0 && open_rect.1 >= 170.0,
            "PointMenu must open near (240, 180), got {open_rect:?}"
        );

        let item = live_menu_item_window_rects(&offscreen)[0];
        let click_pos = Point::new(
            CssPx(((item.0 + item.2) * 0.5) as f32),
            CssPx(((item.1 + item.3) * 0.5) as f32),
        );
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(click_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::from_origin(Duration::from_millis(300)),
        });
        harness.pump();
        assert!(
            position.get_untracked().is_none(),
            "clicking PointMenu item must set position binding to None"
        );

        assert_exiting_menu_stays_near(&mut harness, &offscreen, 16, open_rect);
        assert_exiting_menu_stays_near(&mut harness, &offscreen, 32, open_rect);
        assert_exiting_menu_stays_near(&mut harness, &offscreen, 48, open_rect);

        harness.advance(Duration::from_millis(200));
        harness.settle(16);
        assert!(
            live_role_window_rects(&offscreen, Role::Menu).is_empty(),
            "PointMenu must unmount once exit animation completes"
        );

        // Reopening at a new point moves the anchor to the new coordinates.
        position.set(Some(second_anchor));
        flush();
        harness.advance(Duration::from_millis(240));
        harness.settle(16);
        let reopened = live_role_window_rects(&offscreen, Role::Menu);
        assert_eq!(reopened.len(), 1);
        assert!(
            reopened[0].0 >= 410.0 && reopened[0].1 >= 250.0,
            "reopened PointMenu must anchor near (420, 260), got {:?}",
            reopened[0]
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(800.0, 600.0)
        .run_on(driver, move || {
            let app = Gds::install(Scope::default());
            app.appearance().motion().set_enabled(true);
            let _ = app.appearance().install_window_sheet();

            let position = RwSignal::new_local(Some(first_anchor));
            *position_view.borrow_mut() = Some(position);

            let mut model = MenuModel::new();
            model.item(
                "Copy path",
                Some(IconName::ClipboardCopy),
                None,
                false,
                false,
                UnsyncCallback::new(|()| {}),
            );
            let entries = model.entries;

            view! {
                box(style:width = "100%", style:height = "100%") {
                    PointMenu(position = position) {
                        {render_entries(entries.clone())}
                    }
                }
            }
        })
        .expect("PointMenu exit animation retention test ran");
}
