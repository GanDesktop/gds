use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use zgui::app::Fonts;
use zgui::geom::{CssPx, DevicePx, Edges, Point, Size};
use zgui::platform::{AppHandler, Decorations, PlatformError, Surface, SurfaceEvent};
use zgui::prelude::*;
use zgui::reactive::{RwSignal, flush};
use zgui::view;
use zgui::vocab::{Modifiers, PointerAction, PointerButton, PointerEvent, Timestamp};
use zgui_platform_headless::Harness;

use super::{FooterProps, FrameProps, ToolbarProps, WindowDragAreaProps, WorkspaceFrameProps};
use crate::app::{Gds, test_support::noop_renderer};
use crate::appearance::tokens;
use crate::service::task_manager::Scope;

#[test]
fn frame_mounts_unmaximized_grips_hides_when_tiled_and_splits_columns_cleanly() {
    let clicked = Rc::new(Cell::new(0usize));
    let clicked_ref = Rc::clone(&clicked);
    let menu_slot: Arc<Mutex<Option<NodeRef>>> = Arc::new(Mutex::new(None));
    let menu_driver = Arc::clone(&menu_slot);
    let width_sig_slot: Arc<Mutex<Option<RwSignal<f32, zgui::reactive::LocalStorage>>>> =
        Arc::new(Mutex::new(None));
    let width_sig_driver = Arc::clone(&width_sig_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(800.0),
            DevicePx(500.0),
        )));
        harness.settle(32);

        // Hover over north edge grip to exercise ResizeEdge cursor routing when floating.
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(Point::new(CssPx(320.0), CssPx(2.0))),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);

        let surface = harness
            .platform()
            .offscreens()
            .first()
            .cloned()
            .expect("surface");
        assert!(
            surface
                .cursor_log()
                .contains(&CursorStyle::ResizeNorthSouth),
            "hovering north edge grip sets vertical resize cursor when floating"
        );

        // Collapse sidebar_width to 56px -> floating Frame has 1px CSD border, so menu button
        // center sits at 1 + 28 = 29px in window coords (and exact 28px when tiled!).
        if let Some(sig) = *width_sig_driver.lock().expect("lock") {
            sig.set(tokens::COLLAPSED_SIDEBAR_WIDTH);
            flush();
        }
        harness.settle(32);
        let node = menu_driver.lock().expect("lock").expect("menu ref");
        let bounds = node.window_bounds().expect("menu bounds");
        let scale = node.scale().max(1.0);
        let floating_center_x = (bounds.origin.x.0 + bounds.size.width.0 * 0.5) / scale;
        assert!(
            (floating_center_x - 29.0).abs() < 0.5,
            "32px menu button inside 56px collapsed toolbar column (1px floating frame border) sits at x=29, got {floating_center_x}"
        );

        // Click the menu button inside FrameToolbar — must fire click without starting window drag!
        let button_pos = Point::new(CssPx(29.0), CssPx(24.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(button_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(button_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);

        // Mark surface tiled -> 1px frame border squares to 0px and ResizeGrips unmount,
        // placing menu button center at exact x = 28px!
        harness
            .platform()
            .set_surface_tiled(surface.id(), Edges::ALL);
        harness.settle(16);
        let tiled_bounds = node.window_bounds().expect("tiled menu bounds");
        let tiled_center_x = (tiled_bounds.origin.x.0 + tiled_bounds.size.width.0 * 0.5) / scale;
        assert!(
            (tiled_center_x - 28.0).abs() < 0.5,
            "when tiled (0px frame border), 32px menu button sits dead-center at x=28, got {tiled_center_x}"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_decorations(Decorations::None)
        .with_size(800.0, 500.0)
        .run_on(driver, move || {
            let _gds = Gds::install(Scope::default());
            let sidebar_w = RwSignal::new_local(tokens::SIDEBAR_WIDTH);
            *width_sig_slot.lock().expect("lock") = Some(sidebar_w);
            let clicked = Rc::clone(&clicked_ref);
            let menu_ref = NodeRef::new();
            *menu_slot.lock().expect("lock") = Some(menu_ref);

            let menu_btn = AnyView::new(view! {
                control(
                    node_ref = menu_ref,
                    tabindex = Focus::Sequential,
                    style:width = "32px",
                    style:height = "32px",
                    on:click = move |_| clicked.set(clicked.get() + 1)
                ) {"M"}
            });
            let toolbar_controls = AnyView::new(view! {
                WindowDragArea { text {"Address"} }
            });
            let sidebar_body = AnyView::new(view! { box { text {"Nav"} } });
            let main_body = AnyView::new(view! { box { text {"Files"} } });
            let status_body = AnyView::new(view! { text {"5 items"} });

            view! {
                Frame(sidebar_width = Signal::from(sidebar_w)) {
                    Toolbar(menu = menu_btn, controls = toolbar_controls)
                    WorkspaceFrame(
                        sidebar = sidebar_body,
                        content = main_body,
                        paint_content_surface = true
                    )
                    Footer(status = status_body)
                }
            }
        })
        .expect("frame runs headlessly");

    assert_eq!(
        clicked.get(),
        1,
        "menu control inside FrameToolbar must receive primary click without drag interference"
    );
}

#[test]
fn subpage_toolbar_title_is_vertically_centered_with_icon_button() {
    use crate::ui::settings::SubpageToolbarTitleProps;
    use crate::ui::{IconButtonProps, IconName};

    let icon_slot: Arc<Mutex<Option<NodeRef>>> = Arc::new(Mutex::new(None));
    let icon_driver = Arc::clone(&icon_slot);
    let title_text_slot: Arc<Mutex<Option<NodeRef>>> = Arc::new(Mutex::new(None));
    let title_text_driver = Arc::clone(&title_text_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(800.0),
            DevicePx(500.0),
        )));
        harness.settle(32);

        let icon_node = icon_driver.lock().expect("lock").expect("icon ref");
        let title_text = title_text_driver.lock().expect("lock").expect("text ref");
        let scale = icon_node.scale().max(1.0);
        let ib = icon_node.window_bounds().expect("icon bounds");
        let tb = title_text.window_bounds().expect("title text bounds");

        let icon_cy = (ib.origin.y.0 + ib.size.height.0 * 0.5) / scale;
        let text_cy = (tb.origin.y.0 + tb.size.height.0 * 0.5) / scale;
        let text_h = tb.size.height.0 / scale;

        assert!(
            text_h >= 12.0,
            "SubpageToolbarTitle text height must be non-zero (>=12px), got {text_h:.2} (tb={tb:?})"
        );
        assert!(
            (text_cy - icon_cy).abs() <= 1.5,
            "SubpageToolbarTitle text center ({text_cy:.2}, h={text_h:.2}, y={:.2}) must align vertically with IconButton center ({icon_cy:.2}, y={:.2}, h={:.2})",
            tb.origin.y.0 / scale,
            ib.origin.y.0 / scale,
            ib.size.height.0 / scale,
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::system())
        .with_renderer(Box::new(noop_renderer))
        .with_decorations(Decorations::None)
        .with_size(800.0, 500.0)
        .run_on(driver, move || {
            let _gds = Gds::install(Scope::default());
            let icon_ref = NodeRef::new();
            let title_text_ref = NodeRef::new();
            *icon_slot.lock().expect("lock") = Some(icon_ref);
            *title_text_slot.lock().expect("lock") = Some(title_text_ref);

            let toolbar_controls = AnyView::new(view! {
                row(
                    style:display = "flex",
                    style:flex-direction = "row",
                    style:align-items = "center",
                    style:flex = "1",
                    style:min-width = "0",
                    style:height = "100%",
                    style:gap = "6px",
                ) {
                    IconButton(
                        node_ref = icon_ref,
                        icon = IconName::PanelLeft,
                        label = "Toggle sidebar",
                    )
                    SubpageToolbarTitle(label = "Settings > Security") {}
                    WindowDragArea(class = "gds-subpage-toolbar-title") {
                        text(node_ref = title_text_ref, class = "gds-subpage-toolbar-title-text") {
                            "Settings > Security"
                        }
                    }
                }
            });

            view! {
                Frame(sidebar_width = Signal::stored_local(tokens::SIDEBAR_WIDTH)) {
                    Toolbar(menu = AnyView::new(()), controls = toolbar_controls)
                    WorkspaceFrame(
                        sidebar = AnyView::new(view! { box {} }),
                        content = AnyView::new(view! { box {} }),
                    )
                }
            }
        })
        .expect("subpage toolbar title test runs headlessly");
}
