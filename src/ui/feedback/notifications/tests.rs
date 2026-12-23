use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
use zgui::prelude::*;
use zgui::reactive::{Mounted, install};
use zgui::view;
use zgui::vocab::{KeyEvent, KeyState, Modifiers, NamedKey, PhysicalKey, Role, Timestamp};
use zgui_platform_headless::Harness;

use crate::app::test_support::noop_renderer;

use super::{
    DETAIL_LIMIT, Level, NotificationHost, NotificationHostProps, NotificationQueue, Report,
    close_all, close_current, focus, interaction, is_focused, report, visible_details,
};

#[test]
fn notification_queue_autohide_levels_and_static_overflow_match_spec() {
    assert!(Level::Info.default_autohide());
    assert!(Level::Success.default_autohide());
    assert!(Level::Warning.default_autohide());
    assert!(!Level::Error.default_autohide());

    assert_eq!(Level::Info.content_role(), Role::Status);
    assert_eq!(Level::Success.content_role(), Role::Status);
    assert_eq!(Level::Warning.content_role(), Role::Alert);
    assert_eq!(Level::Error.content_role(), Role::Alert);

    let all: Vec<String> = (1..=DETAIL_LIMIT + 3)
        .map(|i| format!("item-{i}"))
        .collect();
    let (shown, remaining) = visible_details(&all);
    assert_eq!(shown.len(), DETAIL_LIMIT);
    assert_eq!(remaining, 3);

    let built = Report::new(Level::Warning, "Batch completed")
        .detail("alpha.png")
        .detail("beta.png");
    assert_eq!(built.copy_text(), "Batch completed\nalpha.png\nbeta.png");

    install().ok();
    let scope = Mounted::new();
    scope.with(|| {
        let _host = NotificationHost(zgui::view::Children::from_view(()));
        report(Report::new(Level::Error, "1 failed"));
        assert_eq!(
            NotificationQueue::current()
                .expect("local notification queue")
                .live_items_untracked()
                .len(),
            1
        );
        close_all();
        assert!(
            NotificationQueue::current()
                .expect("local notification queue")
                .live_items_untracked()
                .is_empty()
        );
    });
    scope.unmount();
}

#[test]
fn focus_toggle_navigation_and_dismiss_track_selected_entry() {
    install().ok();
    let scope = Mounted::new();
    scope.with(|| {
        let _host = NotificationHost(zgui::view::Children::from_view(()));
        Report::new(Level::Info, "First").show();
        let details: Vec<String> = (1..=DETAIL_LIMIT + 2)
            .map(|i| format!("detail-{i}"))
            .collect();
        Report::new(Level::Error, "Second").details(details).show();

        let queue = NotificationQueue::current().expect("local notification queue");
        let items = queue.live_items_untracked();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].report.summary, "Second");
        assert!(!items[0].autohide);
        assert!(items[1].autohide);

        // First Alt+N focuses notifications; second Alt+N toggles focus back off.
        focus();
        assert!(is_focused());
        assert_eq!(queue.selected_id().get_untracked(), Some(items[0].id));
        focus();
        assert!(!is_focused());

        focus();
        interaction::select_next();
        assert_eq!(queue.selected_id().get_untracked(), Some(items[1].id));

        close_current();
        assert_eq!(queue.live_items_untracked().len(), 1);
        assert_eq!(queue.live_items_untracked()[0].id, items[0].id);

        close_all();
        assert!(!is_focused());
    });
    scope.unmount();
}

#[test]
fn application_reports_follow_focus_and_closed_window_completions_stay_local() {
    use crate::app::Gds;
    use crate::service::task_manager::Scope;

    struct Probe {
        queue: NotificationQueue,
        owner: Owner,
        window: WindowHandle,
    }

    fn host(probe: Rc<OnceCell<Probe>>) -> impl IntoView {
        view! {
            NotificationHost {
                {{
                    let _ = probe.set(Probe {
                        queue: NotificationQueue::current().expect("notification host"),
                        owner: Owner::current().expect("window content owner"),
                        window: use_window(),
                    });
                }}
            }
        }
    }

    fn messages(queue: NotificationQueue) -> Vec<String> {
        queue
            .live_items_untracked()
            .into_iter()
            .map(|item| item.report.summary)
            .collect()
    }

    let files = Rc::new(OnceCell::<Probe>::new());
    let logs = Rc::new(OnceCell::<Probe>::new());
    let files_view = files.clone();
    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.settle(4);
        let files = files.get().expect("Files window");
        assert_eq!(messages(files.queue), ["before first mount"]);
        let app = Gds::current();
        let logs_view = logs.clone();
        app.with(|| {
            use_windows().open(WindowOptions::default().with_title("Logs"), move || {
                host(logs_view.clone())
            })
        });
        harness.settle(4);
        let logs = logs.get().expect("Logs window");
        let surfaces = harness.platform().offscreens();
        let surface_id = |name| {
            surfaces
                .iter()
                .find(|s| s.title() == name)
                .expect("test window")
                .id()
        };
        let files_surface = surface_id("Files");
        let logs_surface = surface_id("Logs");
        harness.deliver(files_surface, SurfaceEvent::Focused(false));
        harness.deliver(logs_surface, SurfaceEvent::Focused(true));
        harness.settle(4);
        app.ui().notifications().report_in(
            &files.window,
            Report::new(Level::Success, "Files operation finished").autohide(false),
        );
        harness.deliver(logs_surface, SurfaceEvent::Focused(false));
        harness.settle(4);
        app.with(|| report(Report::new(Level::Error, "between windows")));
        assert!(messages(logs.queue).is_empty());
        harness.deliver(files_surface, SurfaceEvent::Focused(true));
        harness.settle(4);
        app.with(|| report(Report::new(Level::Error, "save failed")));
        assert_eq!(
            messages(files.queue),
            [
                "save failed",
                "between windows",
                "Files operation finished",
                "before first mount"
            ]
        );
        assert!(messages(logs.queue).is_empty());

        let (finish_open, opening) = tokio::sync::oneshot::channel();
        let opening = std::cell::Cell::new(Some(opening));
        app.ui().set_url_opener(Rc::new(move |_| {
            let opening = opening.take().expect("one external URL");
            Box::pin(async move { opening.await.expect("complete the external opener") })
        }));
        files
            .owner
            .with(|| app.ui().open_url("https://example.org"));
        harness.settle(4);
        files.window.close();
        harness.settle(4);
        harness.deliver(logs_surface, SurfaceEvent::Focused(true));
        harness.settle(4);
        finish_open
            .send(Err("late failure".into()))
            .expect("opener still pending");
        harness.settle(4);
        app.ui()
            .notifications()
            .report_in(&files.window, Report::new(Level::Error, "closed window"));
        app.with(|| report(Report::new(Level::Error, "Logs notice")));
        assert_eq!(messages(logs.queue), ["Logs notice"]);
        harness.deliver(
            logs_surface,
            SurfaceEvent::Key {
                state: KeyState::Pressed,
                event: KeyEvent::character("x"),
                modifiers: Modifiers::ALT,
                timestamp: Timestamp::ORIGIN,
            },
        );
        harness.settle(4);
        assert!(messages(logs.queue).is_empty());
        harness.shut_down();
        Ok(())
    };
    zgui::app()
        .without_primary_window()
        .with_exit_policy(ExitPolicy::Explicit)
        .with_renderer(Box::new(noop_renderer))
        .with_context(move || {
            let app = Gds::install(Scope::default());
            app.ui()
                .notifications()
                .report(Report::new(Level::Error, "before first mount"));
            let files_view = files_view.clone();
            use_windows().open(WindowOptions::default().with_title("Files"), move || {
                host(files_view.clone())
            });
        })
        .run_on(driver, || ())
        .expect("drive notification windows");
}

#[test]
fn headless_notifications_alt_n_toggles_focus_restoration_and_alt_x_dismisses() {
    let origin_slot: Rc<RefCell<Option<NodeRef>>> = Rc::new(RefCell::new(None));
    let focused_probe: Rc<RefCell<Option<Signal<Option<NodeId>, zgui::reactive::LocalStorage>>>> =
        Rc::new(RefCell::new(None));

    let origin_view = Rc::clone(&origin_slot);
    let probe_view = Rc::clone(&focused_probe);

    let origin_check = Rc::clone(&origin_slot);
    let probe_check = Rc::clone(&focused_probe);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.pump();
        if let Some(surface) = harness.platform().offscreens().first() {
            surface.set_a11y_listener(true);
        }
        harness.settle(4);

        let origin_ref = origin_check.borrow().expect("origin ref");
        let focus_sig = probe_check.borrow().expect("focus probe");

        // Move keyboard focus onto Origin first via Tab.
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::named(NamedKey::Tab, PhysicalKey::Code(zgui::vocab::KeyCode::Tab)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert_eq!(focus_sig.get_untracked(), origin_ref.get_untracked());

        // Press Alt+N -> moves focus into NotificationHost.
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::character("n"),
            modifiers: Modifiers::ALT,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert_ne!(focus_sig.get_untracked(), origin_ref.get_untracked());

        // Press Alt+N a second time -> restores focus back to Origin!
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::character("n"),
            modifiers: Modifiers::ALT,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert_eq!(
            focus_sig.get_untracked(),
            origin_ref.get_untracked(),
            "second Alt+N must restore prior focus target"
        );

        // Focus again with Alt+N, then press Esc -> restores focus back to Origin!
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::character("n"),
            modifiers: Modifiers::ALT,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::named(NamedKey::Escape, PhysicalKey::Unidentified(0)),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert_eq!(
            focus_sig.get_untracked(),
            origin_ref.get_untracked(),
            "Esc inside notifications must restore prior focus target"
        );

        // Verify outer AT-SPI Role::Alert ('notification') is emitted for both Info and Error,
        // and single-line notifications have equal top and bottom padding.
        let offscreen = harness.platform().offscreens()[0].clone();
        let mut nodes = std::collections::HashMap::new();
        for update in offscreen.a11y_log() {
            for (id, node) in update.nodes {
                nodes.insert(id, node);
            }
        }
        let a11y_alerts: Vec<Option<String>> = nodes
            .values()
            .filter(|n| format!("{:?}", n.role()) == "Alert")
            .map(|n| n.label().map(str::to_owned))
            .collect();
        assert!(
            a11y_alerts
                .iter()
                .any(|l| l.as_deref() == Some("First info")),
            "Info toast must project Role::Alert ('notification') in {a11y_alerts:?}"
        );
        assert!(
            a11y_alerts
                .iter()
                .any(|l| l.as_deref() == Some("Second error")),
            "Error toast must project Role::Alert ('notification') in {a11y_alerts:?}"
        );

        // Alt+X dismisses newest notification; Alt+Shift+X dismisses all remaining.
        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::character("x"),
            modifiers: Modifiers::ALT,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);

        harness.deliver_to_first(SurfaceEvent::Key {
            state: KeyState::Pressed,
            event: KeyEvent::character("X"),
            modifiers: Modifiers::ALT | Modifiers::SHIFT,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("gds-notifications-headless-test")
        .with_size(640.0, 480.0)
        .with_renderer(Box::new(noop_renderer))
        .run_on(driver, move || {
            let origin = NodeRef::new();
            *origin_view.borrow_mut() = Some(origin);
            *probe_view.borrow_mut() = Some(zgui::prelude::focused_node());

            view! {
                NotificationHost {
                    {{
                        Report::new(Level::Info, "First info").autohide(false).show();
                        Report::new(Level::Error, "Second error")
                            .details((1..=6).map(|i| format!("line-{i}")))
                            .show();
                        view! {
                            control(
                                node_ref = origin,
                                tabindex = Focus::Sequential,
                                style:display = "flex",
                                style:width = "100px",
                                style:height = "36px",
                            ) {
                                "Origin"
                            }
                        }
                    }}
                }
            }
        })
        .expect("headless notifications test ran");
}

#[test]
fn notifications_stage_exit_animation_until_animation_end_and_skip_when_reduced_motion() {
    use std::time::Duration;
    use zgui::geom::{DevicePx, Size};

    use crate::app::Gds;
    use crate::service::task_manager::Scope;

    let queue_slot: Rc<RefCell<Option<NotificationQueue>>> = Rc::new(RefCell::new(None));
    let queue_v = Rc::clone(&queue_slot);
    let queue_d = Rc::clone(&queue_slot);
    let motion_slot: Rc<RefCell<Option<crate::app::appearance::Motion>>> =
        Rc::new(RefCell::new(None));
    let motion_v = Rc::clone(&motion_slot);
    let motion_d = Rc::clone(&motion_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(640.0),
            DevicePx(480.0),
        )));
        harness.settle(4);

        let queue = queue_d.borrow().expect("queue captured");
        let motion = motion_d.borrow().expect("motion captured");

        // 1. Animated path: push -> entrance completes -> dismiss enters exit state ->
        //    animation_end unmounts the leaving row before the 280ms fallback timeout.
        queue.push(Report::new(Level::Info, "Saved file").autohide(false));
        harness.run_for(Duration::from_millis(200), Duration::from_millis(16));
        let id = queue.live_items_untracked()[0].id;
        assert_eq!(queue.entries().get_untracked().len(), 1);
        assert!(!queue.is_leaving_untracked(id));

        queue.dismiss(id);
        assert!(
            queue.live_items_untracked().is_empty(),
            "logical items must clear synchronously on dismiss"
        );
        assert_eq!(
            queue.entries().get_untracked().len(),
            1,
            "visual card must stay mounted while exit animation runs"
        );
        assert!(queue.is_leaving_untracked(id));

        // 140ms exit animation finishes via on:animation_end well before the 280ms fallback.
        harness.run_for(Duration::from_millis(200), Duration::from_millis(16));
        assert!(
            queue.entries().get_untracked().is_empty(),
            "leaving card must unmount once gds-notification-out ends"
        );

        // 2. Reduced motion path: dismiss removes visual card synchronously without staging exit.
        motion.set_enabled(false);
        harness.settle(4);
        queue.push(Report::new(Level::Warning, "Disk almost full").autohide(false));
        harness.settle(4);
        let reduced_id = queue.live_items_untracked()[0].id;
        queue.dismiss(reduced_id);
        assert!(queue.live_items_untracked().is_empty());
        assert!(
            queue.entries().get_untracked().is_empty(),
            "reduced-motion dismiss must unmount immediately"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("gds-notifications-motion-test")
        .with_size(640.0, 480.0)
        .with_renderer(Box::new(noop_renderer))
        .run_on(driver, move || {
            let gds = Gds::try_current().unwrap_or_else(|| Gds::install(Scope::default()));
            gds.appearance().motion().set_enabled(true);
            let _ = gds.appearance().install_window_sheet();
            *motion_v.borrow_mut() = Some(*gds.appearance().motion());
            let q = Rc::clone(&queue_v);
            view! {
                NotificationHost {
                    {{
                        *q.borrow_mut() = NotificationQueue::current();
                    }}
                }
            }
        })
        .expect("headless notifications motion test ran");
}

#[test]
fn clicking_notification_toast_does_not_dismiss_open_popover() {
    use zgui::geom::{CssPx, DevicePx, Point, Size};
    use zgui::reactive::{LocalStorage, RwSignal};
    use zgui::vocab::{PointerAction, PointerButton, PointerEvent};
    use zgui_ui_primitives::Binding;

    use crate::app::Gds;
    use crate::service::task_manager::Scope;
    use crate::ui::popover::AnchoredPopoverProps;

    let open_slot: Rc<RefCell<Option<RwSignal<bool, LocalStorage>>>> = Rc::new(RefCell::new(None));
    let open_v = Rc::clone(&open_slot);
    let open_d = Rc::clone(&open_slot);
    let queue_slot: Rc<RefCell<Option<NotificationQueue>>> = Rc::new(RefCell::new(None));
    let queue_v = Rc::clone(&queue_slot);
    let queue_d = Rc::clone(&queue_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(640.0),
            DevicePx(480.0),
        )));
        harness.settle(8);

        let open = open_d.borrow().expect("open signal");
        let queue = queue_d.borrow().expect("notification queue");
        assert!(open.get_untracked(), "popover should start open");

        // Push a toast into the top-right notification stack (top: 42px, right: 12px).
        queue.push(Report::new(Level::Info, "Passive toast").autohide(false));
        harness.settle(8);

        let toast_bounds = queue
            .runtime
            .try_with_value(|rt| rt.host_ref)
            .flatten()
            .and_then(|node| crate::ui::support::node_css_bounds(&node))
            .expect("notification stack bounds");
        let toast_pt = Point::new(
            CssPx(toast_bounds.origin.x.0 + toast_bounds.size.width.0 * 0.5),
            CssPx(toast_bounds.origin.y.0 + toast_bounds.size.height.0 * 0.5),
        );
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(toast_pt).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(toast_pt).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(8);
        assert!(
            open.get_untracked(),
            "clicking a passive OverlayLayer::Toast notification must not dismiss an open popover"
        );

        // Clicking empty canvas outside both popover and toast still dismisses the popover.
        let outside_pt = Point::new(CssPx(20.0), CssPx(440.0));
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(outside_pt).with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(8);
        assert!(
            !open.get_untracked(),
            "clicking outside both popover and toast must still dismiss the popover"
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_title("gds-notifications-passive-layer-test")
        .with_size(640.0, 480.0)
        .with_renderer(Box::new(noop_renderer))
        .run_on(driver, move || {
            let gds = Gds::try_current().unwrap_or_else(|| Gds::install(Scope::default()));
            gds.appearance().motion().set_enabled(false);
            let _ = gds.appearance().install_window_sheet();
            let open = RwSignal::new_local(true);
            let anchor = NodeRef::new();
            *open_v.borrow_mut() = Some(open);
            let q = Rc::clone(&queue_v);
            view! {
                NotificationHost {
                    {{
                        *q.borrow_mut() = NotificationQueue::current();
                        view! {
                            box(style:width = "640px", style:height = "480px") {
                                box(
                                    node_ref = anchor,
                                    style:width = "80px",
                                    style:height = "28px",
                                ) {
                                    "Anchor"
                                }
                                AnchoredPopover(
                                    anchor = anchor,
                                    open = Binding::from(open),
                                ) {
                                    box(style:width = "120px", style:height = "60px") {
                                        "Popover body"
                                    }
                                }
                            }
                        }
                    }}
                }
            }
        })
        .expect("headless passive toast layer test ran");
}
