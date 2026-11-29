use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use zgui::app::Fonts;
use zgui::atlas::{SinkError, TextureFormat, TextureId, TextureSink};
use zgui::geom::{CssPx, Device, DevicePx, Point, Rect, Size};
use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
use zgui::prelude::*;
use zgui::reactive::{RwSignal, UnsyncCallback, flush};
use zgui::render::{
    ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
    Renderer, TextureHandle,
};
use zgui::runtime::AppError;
use zgui::view;
use zgui::vocab::{Modifiers, PointerAction, PointerButton, PointerEvent, Role, Timestamp};
use zgui_platform_headless::Harness;

use super::{
    NavItemActionsProps, NavItemContentProps, NavItemHeaderProps, NavItemLabelProps, NavItemProps,
    corner_action, corner_button, hover_action, pinned_icon,
};
use crate::ui::button::IconButtonProps;
use crate::ui::icon::IconName;
use crate::ui::sidebar::{
    SideBarProps, SideBarSectionContentProps, SideBarSectionProps, SidebarPresentation,
};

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

#[test]
fn nav_item_projects_selection_middle_click_and_corner_button_stops_click_propagation() {
    let row_clicks = Rc::new(Cell::new(0usize));
    let middle_clicks = Rc::new(Cell::new(0usize));
    let corner_clicks = Rc::new(Cell::new(0usize));
    let seen_a11y: Arc<Mutex<Option<(Role, Option<bool>)>>> = Arc::new(Mutex::new(None));

    let row_clicks_ref = Rc::clone(&row_clicks);
    let middle_clicks_ref = Rc::clone(&middle_clicks);
    let corner_clicks_ref = Rc::clone(&corner_clicks);
    let seen_a11y_ref = Arc::clone(&seen_a11y);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(240.0),
            DevicePx(120.0),
        )));
        harness.settle(32);

        let surface = harness
            .platform()
            .offscreens()
            .first()
            .cloned()
            .expect("surface");
        for update in surface.a11y_log() {
            for (_, node) in update.nodes {
                if node.role() == Role::Button && node.label() == Some("Inbox") {
                    *seen_a11y_ref.lock().expect("lock") = Some((node.role(), node.is_selected()));
                }
            }
        }

        // Click the revealed corner close button at top-right of the 38x38 collapsed item.
        let corner_pos = Point::new(CssPx(30.0), CssPx(9.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(corner_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(corner_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);

        // Middle-click the row body -> invokes on_middle_click without firing primary on:click.
        let center_pos = Point::new(CssPx(12.0), CssPx(26.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(center_pos).with_button(PointerButton::Middle),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(center_pos).with_button(PointerButton::Middle),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(240.0, 120.0)
        .run_on(driver, move || {
            let row_clicks = Rc::clone(&row_clicks_ref);
            let middle_clicks = Rc::clone(&middle_clicks_ref);
            let corner_clicks = Rc::clone(&corner_clicks_ref);
            let revealed = RwSignal::new_local(true);
            let close_btn = corner_button(
                IconName::X,
                "Close tab",
                UnsyncCallback::new(move |()| corner_clicks.set(corner_clicks.get() + 1)),
            );
            view! {
                column(style:width = "38px") {
                    NavItem(
                        selected = true,
                        drop_target = true,
                        presentation = SidebarPresentation::from_collapsed(true),
                        a11y:label = "Inbox",
                        on_middle_click = UnsyncCallback::new(move |()| {
                            middle_clicks.set(middle_clicks.get() + 1);
                        }),
                        on:click = move |_| row_clicks.set(row_clicks.get() + 1)
                    ) {
                        NavItemContent {
                            NavItemHeader {
                                {pinned_icon(IconName::Folder, true)}
                                NavItemLabel { "Inbox" }
                            }
                        }
                        NavItemActions {
                            {hover_action(view! { text { "2" } }, None)}
                        }
                        {corner_action(close_btn, revealed.into())}
                    }
                }
            }
        })
        .expect("nav item runs headlessly");

    assert_eq!(
        *seen_a11y.lock().expect("lock"),
        Some((Role::Button, Some(true)))
    );
    assert_eq!(corner_clicks.get(), 1);
    assert_eq!(middle_clicks.get(), 1);
    assert_eq!(row_clicks.get(), 0);
}

#[test]
fn corner_action_is_suppressed_when_expanded_and_reveals_on_collapsed_hover() {
    let row_clicks = Rc::new(Cell::new(0usize));
    let expanded_clicks = Rc::new(Cell::new(0usize));
    let corner_clicks = Rc::new(Cell::new(0usize));
    let pres_slot: Arc<Mutex<Option<RwSignal<SidebarPresentation, zgui::reactive::LocalStorage>>>> =
        Arc::new(Mutex::new(None));
    let revealed_slot: Arc<Mutex<Option<RwSignal<bool, zgui::reactive::LocalStorage>>>> =
        Arc::new(Mutex::new(None));

    let row_clicks_driver = Rc::clone(&row_clicks);
    let expanded_clicks_driver = Rc::clone(&expanded_clicks);
    let corner_clicks_driver = Rc::clone(&corner_clicks);
    let row_clicks_view = Rc::clone(&row_clicks);
    let expanded_clicks_view = Rc::clone(&expanded_clicks);
    let corner_clicks_view = Rc::clone(&corner_clicks);
    let pres_driver = Arc::clone(&pres_slot);
    let revealed_driver = Arc::clone(&revealed_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(260.0),
            DevicePx(120.0),
        )));
        harness.settle(32);

        // 1. Expanded (240px SideBar -> 220px NavItem at x=10..230, y=0..38):
        // Hovering the row (and even forcing revealed=true on CornerAction) must NEVER
        // expose or hit-test CornerButton; clicking the shared top-right action overlap
        // at (221, 9) must hit the expanded HoverAction IconButton instead.
        let expanded_action_pos = Point::new(CssPx(221.0), CssPx(9.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(expanded_action_pos),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(expanded_action_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(expanded_action_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);
        assert_eq!(
            corner_clicks_driver.get(),
            0,
            "expanded NavItem hover must never activate CornerAction"
        );
        assert_eq!(
            expanded_clicks_driver.get(),
            1,
            "expanded NavItem hover must activate trailing HoverAction"
        );
        assert_eq!(row_clicks_driver.get(), 0);

        // 2. Collapse to 58px rail (NavItem at x=10..48, y=0..38) with revealed=false:
        // Hovering the collapsed row must reveal CornerAction at (39, 9) while keeping
        // trailing HoverAction hidden.
        if let Some(rev) = *revealed_driver.lock().expect("lock") {
            rev.set(false);
        }
        if let Some(pres) = *pres_driver.lock().expect("lock") {
            pres.set(SidebarPresentation::from_collapsed(true));
            flush();
        }
        harness.settle(32);

        let collapsed_corner_pos = Point::new(CssPx(39.0), CssPx(9.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(collapsed_corner_pos),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(collapsed_corner_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(collapsed_corner_pos).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(16);

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_renderer(Box::new(noop_renderer))
        .with_size(260.0, 120.0)
        .run_on(driver, move || {
            let row_clicks = Rc::clone(&row_clicks_view);
            let expanded_clicks = Rc::clone(&expanded_clicks_view);
            let corner_clicks = Rc::clone(&corner_clicks_view);

            let pres = RwSignal::new_local(SidebarPresentation::from_width(240.0, 240.0, 58.0));
            let corner_revealed = RwSignal::new_local(true);
            *pres_slot.lock().expect("lock") = Some(pres);
            *revealed_slot.lock().expect("lock") = Some(corner_revealed);

            let expanded_close = AnyView::new(view! {
                IconButton(
                    icon = IconName::X,
                    label = "Close expanded",
                    on:click = move |ev: &mut zgui::view::EventCx<'_, zgui::view::events::Click>| {
                        ev.stop_propagation();
                        expanded_clicks.set(expanded_clicks.get() + 1);
                    }
                )
            });
            let collapsed_close = corner_button(
                IconName::X,
                "Close collapsed",
                UnsyncCallback::new(move |()| corner_clicks.set(corner_clicks.get() + 1)),
            );

            view! {
                SideBar(presentation = Signal::from(pres)) {
                    SideBarSection(style:padding = "0 10px") {
                        SideBarSectionContent {
                            NavItem(
                                presentation = Signal::from(pres),
                                a11y:label = "folder_a",
                                on:click = move |_| row_clicks.set(row_clicks.get() + 1)
                            ) {
                                {pinned_icon(IconName::Folder, false)}
                                NavItemContent {
                                    NavItemHeader {
                                        NavItemLabel { "folder_a" }
                                    }
                                }
                                NavItemActions {
                                    {hover_action(view! { box() }, Some(expanded_close))}
                                }
                                {corner_action(collapsed_close, corner_revealed.into())}
                            }
                        }
                    }
                }
            }
        })
        .expect("expanded vs collapsed corner action test runs");

    assert_eq!(expanded_clicks.get(), 1);
    assert_eq!(corner_clicks.get(), 1);
    assert_eq!(row_clicks.get(), 0);
}
