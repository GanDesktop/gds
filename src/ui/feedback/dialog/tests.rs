use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use zgui::geom::{Css, CssPx, Point};
use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
use zgui::prelude::*;
use zgui::reactive::{Mounted, RwSignal, UnsyncCallback, flush, install};
use zgui::runtime::AppError;
use zgui::view;
use zgui::view::current_host;
use zgui::vocab::{KeyEvent, KeyState, Modifiers, Timestamp};
use zgui_platform_headless::Harness;

use super::{
    ConfirmDialogProps, DialogActionsProps, DialogAnchor, DialogCommand, DialogDecision,
    DialogScope, ModalDialogProps, dismiss_transients, register_transient_dismissal,
};
use crate::ui::icon::IconName;
use crate::ui::keytips::{KeytipHostProps, has_active_modal_scope};
use crate::ui::menu::{MenuModel, PointMenuProps, PopupMenuProps, render_entries};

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
fn dialog_commands_scope_and_actions_wire_up_cleanly() {
    assert_eq!(DialogCommand::Confirm.label_id(), "dialog-confirm");
    assert_eq!(DialogCommand::Cancel.label_id(), "dialog-cancel");
    assert!(DialogCommand::Confirm.matches_event(&KeyEvent::character("a"), Modifiers::ALT));
    assert!(DialogCommand::Cancel.matches_event(&KeyEvent::character("c"), Modifiers::ALT));
    assert!(DialogDecision::Confirm.is_confirmed());
    assert!(DialogDecision::Cancel.is_cancelled());
    assert!(DialogDecision::Dismiss.is_cancelled());

    install().ok();
    let scope = Mounted::new();
    scope.with(|| {
        assert!(!has_active_modal_scope());
        let inner = Mounted::new();
        inner.with(|| {
            let _dialog_scope = DialogScope::enter();
            assert!(has_active_modal_scope());
        });
        inner.unmount();
        assert!(!has_active_modal_scope());

        let dismissed = Rc::new(Cell::new(0usize));
        let dismissed_cb = Rc::clone(&dismissed);
        let guard = register_transient_dismissal(move || {
            dismissed_cb.set(dismissed_cb.get() + 1);
        });
        dismiss_transients();
        assert_eq!(dismissed.get(), 1);
        drop(guard);
        dismiss_transients();
        assert_eq!(
            dismissed.get(),
            1,
            "dropped TransientDismissGuard must unregister callback cleanly"
        );

        let open = RwSignal::new_local(true);
        let _dialog = view! {
            ConfirmDialog(
                open = open,
                title = "Delete?",
                primary_icon = IconName::Trash,
                destructive = true,
                on_decision = UnsyncCallback::new(|_| {}),
            )
        };
        assert!(open.get_untracked());
    });
    scope.unmount();
}

#[test]
fn headless_modal_dialog_dispatches_alt_a_and_alt_c_and_suppresses_workspace_keytips() {
    let decisions: Rc<Cell<Option<DialogDecision>>> = Rc::new(Cell::new(None));
    let open_slot: Rc<Cell<Option<RwSignal<bool, zgui::reactive::LocalStorage>>>> =
        Rc::new(Cell::new(None));

    let decisions_view = Rc::clone(&decisions);
    let open_view = Rc::clone(&open_slot);

    let decisions_check = Rc::clone(&decisions);
    let open_check = Rc::clone(&open_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.settle(4);

        let open_sig = open_check.get().expect("open signal");
        assert!(open_sig.get_untracked());
        assert!(
            has_active_modal_scope(),
            "open ModalDialog must activate DialogScope"
        );

        // Pressing Alt+A confirms the modal dialog.
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::character("a"),
            modifiers: Modifiers::ALT,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert_eq!(decisions_check.get(), Some(DialogDecision::Confirm));
        assert!(!open_sig.get_untracked());
        assert!(
            !has_active_modal_scope(),
            "closed ModalDialog must release DialogScope"
        );

        // Re-open and press Alt+C to cancel.
        decisions_check.set(None);
        open_sig.set(true);
        harness.settle(4);
        assert!(has_active_modal_scope());
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::character("c"),
            modifiers: Modifiers::ALT,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert_eq!(decisions_check.get(), Some(DialogDecision::Cancel));
        assert!(
            !has_active_modal_scope(),
            "cancelled ModalDialog must release DialogScope"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("gds-dialog-scope-test")
        .with_size(480.0, 320.0)
        .with_renderer(Box::new(|_surface: &Arc<dyn Surface>, target| {
            let mut renderer = HeadlessSink::default();
            zgui::render::Renderer::configure(&mut renderer, target);
            Ok::<_, AppError>(Box::new(renderer) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let open = RwSignal::new_local(true);
            open_view.set(Some(open));
            let cb = Rc::clone(&decisions_view);
            let cb_actions = Rc::clone(&decisions_view);
            view! {
                KeytipHost {
                    ModalDialog(
                        open = open,
                        on_decision = UnsyncCallback::new(move |d| cb.set(Some(d))),
                    ) {
                        {{
                            let cb_actions = Rc::clone(&cb_actions);
                            view! {
                                DialogActions(
                                    primary_label = "Delete",
                                    primary_icon = IconName::Trash,
                                    destructive = true,
                                    on_decision = UnsyncCallback::new(move |d| cb_actions.set(Some(d))),
                                )
                            }
                        }}
                    }
                }
            }
        })
        .expect("headless modal dialog test ran");
}

#[test]
fn opening_modal_dismisses_open_menus_and_confirm_dialog_restores_anchor_on_external_close() {
    let popup_open_slot: Rc<RefCell<Option<RwSignal<bool, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let point_position_slot: Rc<
        RefCell<Option<RwSignal<Option<Point<CssPx, Css>>, LocalStorage>>>,
    > = Rc::new(RefCell::new(None));
    let confirm_open_slot: Rc<RefCell<Option<RwSignal<bool, LocalStorage>>>> =
        Rc::new(RefCell::new(None));
    let anchor_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
    let focus_slot: Rc<RefCell<Option<Signal<Option<NodeId>, LocalStorage>>>> =
        Rc::new(RefCell::new(None));

    let popup_open_view = Rc::clone(&popup_open_slot);
    let point_position_view = Rc::clone(&point_position_slot);
    let confirm_open_view = Rc::clone(&confirm_open_slot);
    let anchor_view = Rc::clone(&anchor_slot);
    let focus_view = Rc::clone(&focus_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.settle(6);

        let popup_open = popup_open_slot.borrow().expect("popup open");
        let point_position = point_position_slot.borrow().expect("point position");
        let confirm_open = confirm_open_slot.borrow().expect("confirm open");
        let anchor_ref = anchor_slot.borrow().expect("anchor ref");
        let host_focus = focus_slot.borrow().expect("host focus");

        // Open both PopupMenu and PointMenu.
        popup_open.set(true);
        point_position.set(Some(Point::new(CssPx(80.0), CssPx(80.0))));
        flush();
        harness.settle(6);
        assert!(popup_open.get_untracked());
        assert!(point_position.get_untracked().is_some());

        // Opening ConfirmDialog (composed over ModalDialog) automatically dismisses both menus!
        confirm_open.set(true);
        flush();
        harness.settle(6);
        assert!(
            !popup_open.get_untracked(),
            "ModalDialog opening must dismiss open PopupMenu"
        );
        assert!(
            point_position.get_untracked().is_none(),
            "ModalDialog opening must dismiss open PointMenu"
        );

        // External close of ConfirmDialog must restore focus to `DialogAnchor`.
        confirm_open.set(false);
        flush();
        harness.settle(6);
        assert_eq!(
            host_focus.get_untracked(),
            anchor_ref.get_untracked(),
            "ConfirmDialog composed over ModalDialog must restore anchor focus on external close"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("gds-dialog-transient-dismiss-test")
        .with_size(480.0, 320.0)
        .with_renderer(Box::new(|_surface: &Arc<dyn Surface>, target| {
            let mut renderer = HeadlessSink::default();
            zgui::render::Renderer::configure(&mut renderer, target);
            Ok::<_, AppError>(Box::new(renderer) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let popup_open = RwSignal::new_local(false);
            let point_position = RwSignal::new_local(None::<Point<CssPx, Css>>);
            let confirm_open = RwSignal::new_local(false);
            let anchor_ref = NodeRef::new();

            *popup_open_view.borrow_mut() = Some(popup_open);
            *point_position_view.borrow_mut() = Some(point_position);
            *confirm_open_view.borrow_mut() = Some(confirm_open);
            *anchor_view.borrow_mut() = Some(anchor_ref);
            *focus_view.borrow_mut() = current_host().map(|h| h.focused());

            let mut model = MenuModel::new();
            model.item(
                "Action",
                None,
                None,
                false,
                false,
                UnsyncCallback::new(|()| {}),
            );
            let point_entries = model.entries.clone();
            let model_sig = Signal::stored_local(model);

            view! {
                KeytipHost {
                    column {
                        box(node_ref = anchor_ref, tabindex = Focus::Sequential) {
                            text { "Anchor" }
                        }
                        PopupMenu(
                            open = popup_open,
                            model = model_sig,
                            trigger = || AnyView::new(view! { text { "Menu" } }),
                        )
                        PointMenu(position = point_position) {
                            {render_entries(point_entries.clone())}
                        }
                        ConfirmDialog(
                            open = confirm_open,
                            title = "Proceed?",
                            anchor = DialogAnchor::new(anchor_ref),
                            on_decision = UnsyncCallback::new(|_| {}),
                        )
                    }
                }
            }
        })
        .expect("transient dismissal and confirm dialog anchor restore test ran");
}
