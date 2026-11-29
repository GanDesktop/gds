use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use zgui::app::Fonts;
use zgui::atlas::{SinkError, TextureFormat, TextureId, TextureSink};
use zgui::geom::{CssPx, Device, DevicePx, Edges, Point, Rect, Size};
use zgui::platform::{AppHandler, Decorations, PlatformError, Surface, SurfaceEvent};
use zgui::prelude::*;
use zgui::reactive::{Mounted, RwSignal, flush, install};
use zgui::render::{
    ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
    Renderer, TextureHandle,
};
use zgui::runtime::AppError;
use zgui::view;
use zgui::vocab::{Modifiers, PointerAction, PointerButton, PointerEvent, Timestamp};
use zgui_platform_headless::Harness;

use super::{FooterProps, FrameProps, ToolbarProps, WindowDragAreaProps, WorkspaceFrameProps};
use crate::app::Gds;
use crate::appearance::{theme, tokens};
use crate::service::task_manager::Scope;

struct NoopSink;

impl TextureSink for NoopSink {
    fn create_texture(
        &mut self,
        _: TextureId,
        _: zgui::geom::Size<i32, Device>,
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

#[derive(Default)]
struct SheetRecordingHost {
    sheets: std::cell::RefCell<std::collections::HashMap<String, String>>,
}

impl SheetRecordingHost {
    fn stylesheet(&self, name: &str) -> Option<String> {
        self.sheets.borrow().get(name).cloned()
    }
}

impl zgui::view::ViewHost for SheetRecordingHost {
    fn border_box(&self, _: zgui::view::NodeId) -> Option<Rect<DevicePx, Device>> {
        None
    }
    fn window_box(&self, _: zgui::view::NodeId) -> Option<Rect<DevicePx, Device>> {
        None
    }
    fn scale(&self) -> f32 {
        1.0
    }
    fn scroll_position(&self, _: zgui::view::NodeId) -> zgui::view::ScrollPosition {
        zgui::view::ScrollPosition::default()
    }
    fn scroll_to(
        &self,
        _: zgui::view::NodeId,
        _: zgui::view::ScrollTarget,
        _: zgui::view::ScrollBehavior,
    ) {
    }
    fn freeze_scrolling(&self, _: bool) {}
    fn focus(&self, _: zgui::view::NodeId) {}
    fn focused(&self) -> Signal<Option<zgui::view::NodeId>, zgui::reactive::LocalStorage> {
        Signal::derive_local(|| None)
    }
    fn contains(&self, _: zgui::view::NodeId, _: zgui::view::NodeId) -> bool {
        false
    }
    fn focusables(&self, _: zgui::view::NodeId) -> Vec<zgui::view::NodeId> {
        Vec::new()
    }
    fn focus_move(
        &self,
        _: zgui::view::NodeId,
        _: zgui::view::FocusMove,
    ) -> Option<zgui::view::NodeId> {
        None
    }
    fn push_focus_trap(
        &self,
        _: zgui::view::NodeId,
        _: zgui::view::FocusTrapOptions,
    ) -> zgui::view::FocusTrapId {
        zgui::view::FocusTrapId::new(0)
    }
    fn pop_focus_trap(&self, _: zgui::view::FocusTrapId) {}
    fn add_window_shortcut(&self, _: zgui::view::NodeId) {}
    fn remove_window_shortcut(&self, _: zgui::view::NodeId) {}
    fn is_text_entry(&self, _: zgui::view::NodeId) -> bool {
        false
    }
    fn selection(&self, _: zgui::view::NodeId) -> Option<core::ops::Range<usize>> {
        None
    }
    fn set_selection(&self, _: zgui::view::NodeId, _: core::ops::Range<usize>) {}
    fn select_all(&self, _: zgui::view::NodeId) {}
    fn set_value(&self, _: zgui::view::NodeId, _: &str) {}
    fn running_animations(&self, _: zgui::view::NodeId) -> usize {
        0
    }
    fn schedule(
        &self,
        _: core::time::Duration,
        _: zgui::view::Repeat,
        _: Rc<dyn Fn()>,
    ) -> zgui::view::TimerId {
        zgui::view::TimerId::new(0)
    }
    fn cancel_timer(&self, _: zgui::view::TimerId) {}
    fn request_frame_callback(&self, _: Rc<dyn Fn(Timestamp)>) -> zgui::view::FrameRequestId {
        zgui::view::FrameRequestId::new(0)
    }
    fn cancel_frame_callback(&self, _: zgui::view::FrameRequestId) {}
    fn precedes(&self, _: zgui::view::NodeId, _: zgui::view::NodeId) -> bool {
        false
    }
    fn install_stylesheet(&self, name: &str, css: &str) {
        self.sheets
            .borrow_mut()
            .insert(name.to_owned(), css.to_owned());
    }
    fn remove_stylesheet(&self, name: &str) {
        self.sheets.borrow_mut().remove(name);
    }
}

#[test]
fn swapping_overlapping_frames_preserves_gds_appearance_stylesheet() {
    // Regression test for #95: mounting Frame B before Frame A drops must NEVER uninstall
    // `"gds-appearance"` from the window document while Frame B remains mounted!
    install().ok();
    let stub = Rc::new(SheetRecordingHost::default());
    let window_root = Mounted::new();
    window_root.with(|| {
        zgui::view::provide_host(zgui::view::HostHandle::from_rc(Rc::clone(&stub) as Rc<_>));
        let gds = Gds::install(Scope::default());

        let frame_a = Mounted::new();
        frame_a.with(|| {
            assert!(gds.appearance().install_window_sheet());
        });
        assert!(
            stub.stylesheet(theme::APPEARANCE_SHEET).is_some(),
            "Frame A installs gds-appearance"
        );

        // Mount Frame B BEFORE dropping Frame A (exact sequence when switching views).
        let frame_b = Mounted::new();
        frame_b.with(|| {
            assert!(gds.appearance().install_window_sheet());
        });

        // Now unmount Frame A while Frame B stays mounted!
        frame_a.unmount();
        assert!(
            stub.stylesheet(theme::APPEARANCE_SHEET).is_some(),
            "gds-appearance MUST remain installed after Frame A unmounts while Frame B is mounted"
        );

        // Verify reactive updates STILL propagate to the window while Frame B is mounted!
        gds.appearance().theme().update_window_corners(true);
        flush();
        let active_css = stub
            .stylesheet(theme::APPEARANCE_SHEET)
            .expect("gds-appearance still present after theme update");
        assert!(
            active_css.contains("--gds-radius-window: 10px;"),
            "reactive RenderEffect must survive Frame A unmounting"
        );

        // Unmounting Frame B (last holder) removes the sheet cleanly.
        frame_b.unmount();
        assert!(
            stub.stylesheet(theme::APPEARANCE_SHEET).is_none(),
            "gds-appearance is removed once the last Frame in the window unmounts"
        );
    });
    window_root.unmount();
}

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
