use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use zgui::app::Fonts;
use zgui::geom::{CssPx, DevicePx, Point, Size};
use zgui::platform::{AppHandler, PlatformError, Surface, SurfaceEvent};
use zgui::prelude::*;
use zgui::reactive::{Mounted, UnsyncCallback, install};
use zgui::runtime::AppError;
use zgui::vocab::{Modifiers, PointerAction, PointerButton, PointerEvent, Timestamp};
use zgui_platform_headless::Harness;

use super::DragOverlayState;

#[test]
fn drag_overlay_state_tracks_begin_move_and_completion() {
    install().ok();
    let scope = Mounted::new();
    scope.with(|| {
        let drag = DragOverlayState::<&'static str>::new();
        assert!(!drag.is_active().get_untracked());

        drag.begin("3 items", 120.0, 240.0);
        assert!(drag.is_active().get_untracked());
        assert_eq!(drag.payload().get_untracked(), Some("3 items"));
        assert_eq!(drag.position().get_untracked(), (120.0, 240.0));

        drag.move_to(180.0, 260.0);
        drag.set_hovered_target(Some("Documents".to_owned()));
        assert_eq!(drag.position().get_untracked(), (180.0, 260.0));
        assert_eq!(
            drag.hovered_target().get_untracked().as_deref(),
            Some("Documents")
        );

        assert_eq!(drag.end(), Some("3 items"));
        assert!(!drag.is_active().get_untracked());
        assert_eq!(drag.hovered_target().get_untracked(), None);

        drag.begin("other", 0.0, 0.0);
        drag.cancel();
        assert!(!drag.is_active().get_untracked());
    });
    scope.unmount();
}

#[test]
fn source_attrs_enforces_five_pixel_threshold_before_starting_drag() {
    #[derive(Default)]
    struct Sink {
        atlas: zgui::atlas::MemorySink,
        target: Option<zgui::render::RenderTarget>,
    }

    impl zgui::render::Renderer for Sink {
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
            _: zgui::render::ExternalTexture,
        ) -> zgui::render::TextureHandle {
            zgui::render::TextureHandle(0)
        }
        fn release_external(&mut self, _: zgui::render::TextureHandle) {}
        fn memory(&self) -> zgui::render::MemoryReport {
            zgui::render::MemoryReport::default()
        }
        fn draw(
            &mut self,
            _: &zgui::scene::Scene,
            _: &zgui::bits::DamageSet,
        ) -> zgui::render::FrameOutcome {
            zgui::render::FrameOutcome::Presented(zgui::render::FrameStats::default())
        }
        fn texture_sink(&mut self) -> &mut dyn zgui::atlas::TextureSink {
            &mut self.atlas
        }
    }

    let dropped: Rc<RefCell<Vec<(&'static str, (f32, f32))>>> = Rc::new(RefCell::new(Vec::new()));
    let dropped_view = Rc::clone(&dropped);
    let dropped_driver = Rc::clone(&dropped);
    let drag_slot: Rc<RefCell<Option<DragOverlayState<&'static str>>>> =
        Rc::new(RefCell::new(None));
    let drag_slot_view = Rc::clone(&drag_slot);
    let drag_slot_driver = Rc::clone(&drag_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(200.0),
            DevicePx(100.0),
        )));
        harness.settle(8);
        let drag = drag_slot_driver.borrow().expect("drag state");

        // Sub-5px jitter (3px) must not begin a drag or emit a drop.
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(Point::new(CssPx(20.0), CssPx(20.0)))
                .with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(Point::new(CssPx(23.0), CssPx(20.0))),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert!(!drag.is_active().get_untracked());
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(Point::new(CssPx(23.0), CssPx(20.0)))
                .with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert!(dropped_driver.borrow().is_empty());

        // Crossing >= 5px threshold begins the drag, captures pointer, and delivers drop.
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Pressed,
            event: PointerEvent::mouse(Point::new(CssPx(20.0), CssPx(20.0)))
                .with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Moved,
            event: PointerEvent::mouse(Point::new(CssPx(26.0), CssPx(20.0))),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert!(drag.is_active().get_untracked());
        harness.deliver_to_first(SurfaceEvent::Pointer {
            action: PointerAction::Released,
            event: PointerEvent::mouse(Point::new(CssPx(140.0), CssPx(70.0)))
                .with_button(PointerButton::Primary),
            modifiers: Modifiers::NONE,
            timestamp: Timestamp::ORIGIN,
        });
        harness.settle(4);
        assert!(!drag.is_active().get_untracked());
        assert_eq!(
            *dropped_driver.borrow(),
            vec![("files-batch", (140.0, 70.0))]
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(200.0, 100.0)
        .with_renderer(Box::new(|_: &Arc<dyn Surface>, target| {
            let mut sink = Sink::default();
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let drag = DragOverlayState::<&'static str>::new();
            *drag_slot_view.borrow_mut() = Some(drag);
            let out = Rc::clone(&dropped_view);
            let attrs = drag.source_attrs(
                || Some("files-batch"),
                Some(UnsyncCallback::new(move |entry| {
                    out.borrow_mut().push(entry);
                })),
            );
            zgui::view! {
                box(style:width = "200px", style:height = "100px", {..attrs}) {
                    text { "Draggable row" }
                }
            }
        })
        .expect("drag threshold test ran");
}

#[test]
fn file_drop_target_negotiates_lazy_hover_and_defers_drop_handle() {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU8, Ordering};
    use zgui::platform::DragEvent;

    use super::{
        ExternalFileDrop, FileDropBehavior, FileDropOptions, FileDropRejection, FileDropTarget,
        file_drop_target_attrs,
    };

    #[derive(Default)]
    struct Sink {
        atlas: zgui::atlas::MemorySink,
        target: Option<zgui::render::RenderTarget>,
    }

    impl zgui::render::Renderer for Sink {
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
            _: zgui::render::ExternalTexture,
        ) -> zgui::render::TextureHandle {
            zgui::render::TextureHandle(0)
        }
        fn release_external(&mut self, _: zgui::render::TextureHandle) {}
        fn memory(&self) -> zgui::render::MemoryReport {
            zgui::render::MemoryReport::default()
        }
        fn draw(
            &mut self,
            _: &zgui::scene::Scene,
            _: &zgui::bits::DamageSet,
        ) -> zgui::render::FrameOutcome {
            zgui::render::FrameOutcome::Presented(zgui::render::FrameStats::default())
        }
        fn texture_sink(&mut self) -> &mut dyn zgui::atlas::TextureSink {
            &mut self.atlas
        }
    }

    let captured_drop: Rc<RefCell<Option<ExternalFileDrop>>> = Rc::new(RefCell::new(None));
    let drop_view = Rc::clone(&captured_drop);
    let drop_driver = Rc::clone(&captured_drop);
    let captured_rejections: Rc<RefCell<Vec<FileDropRejection>>> =
        Rc::new(RefCell::new(Vec::new()));
    let rejections_view = Rc::clone(&captured_rejections);
    let rejections_driver = Rc::clone(&captured_rejections);
    let allow_gate = Rc::new(std::cell::Cell::new(true));
    let gate_view = Rc::clone(&allow_gate);
    let gate_driver = Rc::clone(&allow_gate);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(200.0),
            DevicePx(100.0),
        )));
        harness.settle(8);

        let surface = harness.platform().offscreens()[0].clone();
        let offer = DragOfferId::new(1);

        // Lazy Wayland hover carries mime_types with empty paths and must negotiate Copy|Move.
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: Point::new(CssPx(40.0), CssPx(40.0)),
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(
                offer,
                DragDecision::accept(
                    "text/uri-list",
                    DragActions::COPY | DragActions::MOVE,
                    Some(DragAction::Move),
                ),
            )]
        );

        // When the dynamic gate disallows dropping (e.g. self-directory), hover rejects.
        gate_driver.set(false);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Moved {
            offer,
            position: Point::new(CssPx(45.0), CssPx(40.0)),
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(offer, DragDecision::reject())]
        );

        // Dropping while gate disallows rejects the DropHandle and notifies on_reject.
        let disallowed_settled = Arc::new(AtomicU8::new(0));
        let disallowed_cb = Arc::clone(&disallowed_settled);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: vec![PathBuf::from("/tmp/self-dir")],
            payload: None,
            position: Point::new(CssPx(45.0), CssPx(40.0)),
            handle: DropHandle::new(move |ok| {
                disallowed_cb.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
            }),
        }));
        harness.settle(4);
        assert_eq!(disallowed_settled.load(Ordering::Relaxed), 2);
        assert!(drop_driver.borrow().is_none());

        // Re-enable gate and drop with empty paths -> rejects and notifies EmptyPaths.
        gate_driver.set(true);
        let empty_settled = Arc::new(AtomicU8::new(0));
        let empty_cb = Arc::clone(&empty_settled);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            payload: None,
            position: Point::new(CssPx(45.0), CssPx(40.0)),
            handle: DropHandle::new(move |ok| {
                empty_cb.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
            }),
        }));
        harness.settle(4);
        assert_eq!(empty_settled.load(Ordering::Relaxed), 2);
        assert_eq!(
            *rejections_driver.borrow(),
            vec![FileDropRejection::Disallowed, FileDropRejection::EmptyPaths]
        );

        // Drop with valid paths -> DropHandle stays pending until caller completes it.
        let settled = Arc::new(AtomicU8::new(0));
        let settled_cb = Arc::clone(&settled);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: vec![PathBuf::from("/tmp/moved.txt")],
            payload: None,
            position: Point::new(CssPx(45.0), CssPx(40.0)),
            handle: DropHandle::new(move |ok| {
                settled_cb.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
            }),
        }));
        harness.settle(4);
        assert_eq!(settled.load(Ordering::Relaxed), 0);

        let received = drop_driver
            .borrow_mut()
            .take()
            .expect("drop payload delivered");
        assert_eq!(received.action, Some(DragAction::Move));
        assert_eq!(received.paths, vec![PathBuf::from("/tmp/moved.txt")]);
        received.handle.expect("DropHandle forwarded").complete();
        assert_eq!(settled.load(Ordering::Relaxed), 1);

        // Pure `application/vnd.portal.filetransfer` offer negotiates the portal MIME and
        // forwards its raw payload without prematurely rejecting on empty `paths`.
        let portal_offer = DragOfferId::new(2);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: portal_offer,
            mime_types: vec![super::PORTAL_FILE_TRANSFER_MIME.to_owned()],
            source_actions: DragActions::COPY,
            action: Some(DragAction::Copy),
            paths: Vec::new(),
            position: Point::new(CssPx(40.0), CssPx(40.0)),
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(
                portal_offer,
                DragDecision::accept(
                    super::PORTAL_FILE_TRANSFER_MIME,
                    DragActions::COPY | DragActions::MOVE,
                    Some(DragAction::Move),
                ),
            )]
        );
        let portal_settled = Arc::new(AtomicU8::new(0));
        let portal_cb = Arc::clone(&portal_settled);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer: portal_offer,
            mime_types: vec![super::PORTAL_FILE_TRANSFER_MIME.to_owned()],
            source_actions: DragActions::COPY,
            action: Some(DragAction::Copy),
            paths: Vec::new(),
            payload: Some(DragMime::new(
                super::PORTAL_FILE_TRANSFER_MIME,
                b"portal-key-99",
            )),
            position: Point::new(CssPx(45.0), CssPx(40.0)),
            handle: DropHandle::new(move |ok| {
                portal_cb.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
            }),
        }));
        harness.settle(4);
        let portal_received = drop_driver
            .borrow_mut()
            .take()
            .expect("portal drop delivered");
        assert!(portal_received.paths.is_empty());
        assert!(portal_received.offers_portal_file_transfer());
        assert_eq!(
            portal_received.portal_transfer_payload(),
            Some(b"portal-key-99".as_slice())
        );
        portal_received
            .handle
            .expect("portal DropHandle forwarded")
            .complete();
        assert_eq!(portal_settled.load(Ordering::Relaxed), 1);

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(200.0, 100.0)
        .with_renderer(Box::new(|_: &Arc<dyn Surface>, target| {
            let mut sink = Sink::default();
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let out = Rc::clone(&drop_view);
            let rej = Rc::clone(&rejections_view);
            let gate = Rc::clone(&gate_view);
            let attrs = file_drop_target_attrs(FileDropTarget {
                active: Signal::stored_local(false),
                options: FileDropOptions::copy_or_move(DragAction::Move),
                evaluate: Some(Rc::new(move |_| {
                    if gate.get() {
                        FileDropBehavior::Accept
                    } else {
                        FileDropBehavior::Reject
                    }
                })),
                on_hover_change: None,
                on_drop: Some(UnsyncCallback::new(move |drop| {
                    *out.borrow_mut() = Some(drop);
                })),
                on_reject: Some(UnsyncCallback::new(move |reason| {
                    rej.borrow_mut().push(reason);
                })),
            });
            zgui::view! {
                box(style:width = "200px", style:height = "100px", {..attrs}) {
                    text { "Folder target" }
                }
            }
        })
        .expect("file drop target negotiation test ran");
}

#[test]
fn file_drop_target_supports_quiet_accept_and_pass_through() {
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU8, Ordering};
    use zgui::platform::DragEvent;

    use super::{
        ExternalFileDrop, FileDropBehavior, FileDropOptions, FileDropTarget, file_drop_target_attrs,
    };

    #[derive(Default)]
    struct Sink {
        atlas: zgui::atlas::MemorySink,
        target: Option<zgui::render::RenderTarget>,
    }

    impl zgui::render::Renderer for Sink {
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
            _: zgui::render::ExternalTexture,
        ) -> zgui::render::TextureHandle {
            zgui::render::TextureHandle(0)
        }
        fn release_external(&mut self, _: zgui::render::TextureHandle) {}
        fn memory(&self) -> zgui::render::MemoryReport {
            zgui::render::MemoryReport::default()
        }
        fn draw(
            &mut self,
            _: &zgui::scene::Scene,
            _: &zgui::bits::DamageSet,
        ) -> zgui::render::FrameOutcome {
            zgui::render::FrameOutcome::Presented(zgui::render::FrameStats::default())
        }
        fn texture_sink(&mut self) -> &mut dyn zgui::atlas::TextureSink {
            &mut self.atlas
        }
    }

    let behavior = Rc::new(Cell::new(FileDropBehavior::AcceptQuiet));
    let behavior_view = Rc::clone(&behavior);
    let behavior_driver = Rc::clone(&behavior);
    let hover_events: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let hover_view = Rc::clone(&hover_events);
    let hover_driver = Rc::clone(&hover_events);
    let child_drops: Rc<RefCell<Vec<Vec<PathBuf>>>> = Rc::new(RefCell::new(Vec::new()));
    let child_drops_view = Rc::clone(&child_drops);
    let child_drops_driver = Rc::clone(&child_drops);
    let parent_drops: Rc<RefCell<Vec<Vec<PathBuf>>>> = Rc::new(RefCell::new(Vec::new()));
    let parent_drops_view = Rc::clone(&parent_drops);
    let parent_drops_driver = Rc::clone(&parent_drops);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(200.0),
            DevicePx(100.0),
        )));
        harness.settle(8);

        let surface = harness.platform().offscreens()[0].clone();
        let offer = DragOfferId::new(11);

        // 1. AcceptQuiet negotiates MIME/actions without activating hover callbacks.
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: Point::new(CssPx(40.0), CssPx(40.0)),
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(
                offer,
                DragDecision::accept(
                    "text/uri-list",
                    DragActions::COPY | DragActions::MOVE,
                    Some(DragAction::Move),
                ),
            )]
        );
        assert!(hover_driver.borrow().is_empty());

        // Switching to Accept activates hover callback; switching to PassThrough clears hover
        // and delegates negotiation to the parent drop target.
        behavior_driver.set(FileDropBehavior::Accept);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Moved {
            offer,
            position: Point::new(CssPx(45.0), CssPx(40.0)),
        }));
        harness.settle(4);
        let _ = surface.take_drag_responses();
        assert_eq!(*hover_driver.borrow(), vec![true]);

        behavior_driver.set(FileDropBehavior::PassThrough);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Moved {
            offer,
            position: Point::new(CssPx(46.0), CssPx(40.0)),
        }));
        harness.settle(4);
        assert_eq!(*hover_driver.borrow(), vec![true, false]);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(
                offer,
                DragDecision::accept("text/uri-list", DragActions::COPY, Some(DragAction::Copy)),
            )]
        );

        // Dropping while PassThrough is active lets the parent receive and complete the handle.
        let settled = Arc::new(AtomicU8::new(0));
        let settled_cb = Arc::clone(&settled);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Copy),
            paths: vec![PathBuf::from("/tmp/folder")],
            payload: None,
            position: Point::new(CssPx(46.0), CssPx(40.0)),
            handle: DropHandle::new(move |ok| {
                settled_cb.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
            }),
        }));
        harness.settle(4);
        assert_eq!(settled.load(Ordering::Relaxed), 1);
        assert!(child_drops_driver.borrow().is_empty());
        assert_eq!(
            *parent_drops_driver.borrow(),
            vec![vec![PathBuf::from("/tmp/folder")]]
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(200.0, 100.0)
        .with_renderer(Box::new(|_: &Arc<dyn Surface>, target| {
            let mut sink = Sink::default();
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let child_behavior = Rc::clone(&behavior_view);
            let hover_out = Rc::clone(&hover_view);
            let child_out = Rc::clone(&child_drops_view);
            let parent_out = Rc::clone(&parent_drops_view);
            let child_attrs = file_drop_target_attrs(FileDropTarget {
                active: Signal::stored_local(false),
                options: FileDropOptions::copy_or_move(DragAction::Move),
                evaluate: Some(Rc::new(move |_| child_behavior.get())),
                on_hover_change: Some(UnsyncCallback::new(move |active| {
                    hover_out.borrow_mut().push(active);
                })),
                on_drop: Some(UnsyncCallback::new(move |drop: ExternalFileDrop| {
                    child_out.borrow_mut().push(drop.paths);
                    if let Some(handle) = drop.handle {
                        handle.complete();
                    }
                })),
                on_reject: None,
            });
            let parent_attrs = file_drop_target_attrs(FileDropTarget {
                active: Signal::stored_local(false),
                options: FileDropOptions::copy_only(),
                evaluate: None,
                on_hover_change: None,
                on_drop: Some(UnsyncCallback::new(move |drop: ExternalFileDrop| {
                    parent_out.borrow_mut().push(drop.paths);
                    if let Some(handle) = drop.handle {
                        handle.complete();
                    }
                })),
                on_reject: None,
            });
            zgui::view! {
                box(style:width = "200px", style:height = "100px", {..parent_attrs}) {
                    box(style:width = "200px", style:height = "100px", {..child_attrs}) {
                        text { "Nested target" }
                    }
                }
            }
        })
        .expect("quiet accept and pass-through test ran");
}
