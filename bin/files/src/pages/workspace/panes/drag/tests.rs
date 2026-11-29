use std::{
    cell::RefCell,
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use super::coordinator::{ACTIVE_DRAG_SOURCES, ActiveDragBatch, DragSnapshot, FileDrag};
use crate::{
    entities::file::directory::{Entry, EntryDetails, EntryKind},
    shared::lib::selection::Selection,
};

fn sample_entry(index: usize) -> Entry {
    let name = format!("file-{index:04}.txt");
    Entry::new(
        PathBuf::from(format!("/tmp/drag-test/{name}")),
        name.into(),
        EntryKind::File,
        Some(128),
        None,
        EntryDetails::default(),
    )
}

#[test]
fn drag_for_row_defers_selection_materialization_until_drag_starts() {
    let rows: Arc<[Entry]> = (0..5_000).map(sample_entry).collect::<Vec<_>>().into();
    let selected: Selection<PathBuf> = rows[..1_000]
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    let snapshot = DragSnapshot::new(&rows, &selected);

    let selected_drags: Vec<FileDrag> = rows[..30]
        .iter()
        .map(|entry| snapshot.drag_for_row(entry, true))
        .collect();
    let unselected_drags: Vec<FileDrag> = rows[1_000..1_030]
        .iter()
        .map(|entry| snapshot.drag_for(entry, &selected))
        .collect();
    assert!(!snapshot.is_materialized());

    assert_eq!(unselected_drags[0].paths(), vec![rows[1_000].path.clone()]);
    assert_eq!(unselected_drags[0].count(), 1);
    assert!(!snapshot.is_materialized());

    let expected_selected: Vec<PathBuf> = rows[..1_000]
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    assert_eq!(selected_drags[0].paths(), expected_selected);
    assert!(snapshot.is_materialized());
    assert_eq!(selected_drags[15].count(), 1_000);
}

#[test]
fn file_drag_all_directories_uses_in_memory_entry_metadata_without_fs_probes() {
    use crate::entities::file::directory::LinkTarget;

    // Deliberately use nonexistent paths so any filesystem `path.is_dir()` probe would return false.
    let dir_a = Entry::new(
        PathBuf::from("/nonexistent-drag-probe/FolderA"),
        "FolderA".into(),
        EntryKind::Directory,
        None,
        None,
        EntryDetails::default(),
    );
    let dir_link_details = EntryDetails {
        target: Some(LinkTarget::Resolved {
            kind: EntryKind::Directory,
            content: None,
        }),
        ..EntryDetails::default()
    };
    let dir_link = Entry::new(
        PathBuf::from("/nonexistent-drag-probe/FolderLink"),
        "FolderLink".into(),
        EntryKind::SymbolicLink,
        None,
        None,
        dir_link_details,
    );
    let plain_file = Entry::new(
        PathBuf::from("/nonexistent-drag-probe/file.txt"),
        "file.txt".into(),
        EntryKind::File,
        Some(16),
        None,
        EntryDetails::default(),
    );

    let rows: Arc<[Entry]> = Arc::from([dir_a.clone(), dir_link.clone(), plain_file.clone()]);

    let single_snapshot = DragSnapshot::new(&rows, &Selection::default());
    assert!(
        single_snapshot
            .drag_for_row(&dir_a, false)
            .all_directories()
    );
    assert!(
        single_snapshot
            .drag_for_row(&dir_link, false)
            .all_directories()
    );
    assert!(
        !single_snapshot
            .drag_for_row(&plain_file, false)
            .all_directories()
    );

    let dirs_only_sel: Selection<PathBuf> = [dir_a.path.clone(), dir_link.path.clone()]
        .into_iter()
        .collect();
    let dirs_only_snapshot = DragSnapshot::new(&rows, &dirs_only_sel);
    assert!(
        dirs_only_snapshot
            .drag_for_row(&dir_a, true)
            .all_directories()
    );

    let mixed_sel: Selection<PathBuf> = [dir_a.path.clone(), plain_file.path.clone()]
        .into_iter()
        .collect();
    let mixed_snapshot = DragSnapshot::new(&rows, &mixed_sel);
    assert!(!mixed_snapshot.drag_for_row(&dir_a, true).all_directories());
}

#[test]
fn active_drag_sources_track_and_clear_ghosted_paths() {
    let alpha = PathBuf::from("/tmp/drag-source-alpha.txt");
    let beta = PathBuf::from("/tmp/drag-source-beta.txt");
    let key = 0xfeed_usize;

    assert!(!FileDrag::is_source(&alpha));
    ACTIVE_DRAG_SOURCES.with(|slot| {
        slot.borrow_mut().insert(
            key,
            ActiveDragBatch {
                paths: HashSet::from([alpha.clone()]),
                all_directories: false,
            },
        );
    });
    assert!(FileDrag::is_source(Path::new("/tmp/drag-source-alpha.txt")));
    assert!(!FileDrag::is_source(&beta));

    ACTIVE_DRAG_SOURCES.with(|slot| {
        slot.borrow_mut().remove(&key);
    });
    assert!(!FileDrag::is_source(&alpha));
}

#[test]
fn is_source_or_descendant_blocks_self_and_children_only() {
    let dir = PathBuf::from("/tmp/drag-folder-a");
    let child = PathBuf::from("/tmp/drag-folder-a/nested/sub");
    let sibling = PathBuf::from("/tmp/drag-folder-ab");
    let key = 0xbeef_usize;

    ACTIVE_DRAG_SOURCES.with(|slot| {
        slot.borrow_mut().insert(
            key,
            ActiveDragBatch {
                paths: HashSet::from([dir.clone()]),
                all_directories: true,
            },
        );
    });
    assert!(FileDrag::is_source_or_descendant(&dir));
    assert!(FileDrag::is_source_or_descendant(&child));
    assert!(!FileDrag::is_source_or_descendant(&sibling));

    ACTIVE_DRAG_SOURCES.with(|slot| {
        slot.borrow_mut().remove(&key);
    });
    assert!(!FileDrag::is_source_or_descendant(&dir));
}

#[test]
fn pending_drag_rejection_tracks_leave_window_and_ignores_stale_roundtrips() {
    use std::time::{Duration, Instant};

    use super::coordinator::{
        DragRejectReason, REJECT_CANCEL_WINDOW, clear_pending_drag_rejection,
        clear_pending_drag_rejection_if_left, mark_pending_drag_rejection_left,
        seed_pending_drag_rejection, take_active_drag_rejection,
    };

    let window_key = 0x1234_usize;
    let t0 = Instant::now();

    let seed = || {
        seed_pending_drag_rejection(DragRejectReason::IntoSelf, window_key);
    };

    // Delayed TargetMime(Some) from an earlier hover while still inside our window must NOT
    // clear an active rejection.
    seed();
    clear_pending_drag_rejection_if_left();
    assert_eq!(
        take_active_drag_rejection(t0).map(|(reason, _)| reason),
        Some(DragRejectReason::IntoSelf)
    );

    // Leave followed promptly by Cancelled within REJECT_CANCEL_WINDOW reports the notice.
    seed();
    mark_pending_drag_rejection_left(window_key, t0);
    assert_eq!(
        take_active_drag_rejection(t0 + Duration::from_millis(20)).map(|(reason, _)| reason),
        Some(DragRejectReason::IntoSelf)
    );

    // Once the pointer leaves our window and another app accepts (TargetMime(Some)), clear it.
    seed();
    mark_pending_drag_rejection_left(window_key, t0);
    clear_pending_drag_rejection_if_left();
    assert!(take_active_drag_rejection(t0 + Duration::from_millis(10)).is_none());

    // Leaving our window and cancelling long afterwards (e.g. dropping on desktop) stays quiet.
    seed();
    mark_pending_drag_rejection_left(window_key, t0);
    assert!(
        take_active_drag_rejection(t0 + REJECT_CANCEL_WINDOW + Duration::from_millis(50)).is_none()
    );

    // Moving onto neutral chrome or a valid target clears any prior rejection.
    seed();
    clear_pending_drag_rejection();
    assert!(take_active_drag_rejection(t0).is_none());
}

#[test]
fn external_drop_failures_report_localized_notices_and_skip_same_dir_noop() {
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU8, Ordering};

    use gds::app::Gds;
    use gds::i18n::Language;
    use gds::service::task_manager::Supervisor;
    use gds::ui::drag::ExternalFileDrop;
    use zgui::{
        app::Fonts,
        geom::{DevicePx, Size},
        platform::{AppHandler, PlatformError, Surface, SurfaceEvent},
        prelude::*,
        runtime::AppError,
    };
    use zgui_platform_headless::Harness;

    use crate::entities::location::{places::Places, volumes};
    use crate::entities::preferences;
    use crate::pages::workspace::{shell::Browser, state::LaunchOptions};
    use crate::shared::i18n as files_i18n;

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

    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    let folder_a = home.join("FolderA");
    let folder_sub = folder_a.join("Sub");
    let note = home.join("note.txt");
    std::fs::create_dir_all(&folder_sub).expect("create FolderA/Sub");
    std::fs::write(&note, b"hi").expect("create note.txt");

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let start = home.clone();

    let make_handle = || {
        let state = Arc::new(AtomicU8::new(0));
        let state_cb = Arc::clone(&state);
        let handle = DropHandle::new(move |ok| {
            state_cb.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
        });
        (state, handle)
    };

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(960.0),
            DevicePx(640.0),
        )));
        harness.settle(12);

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        let into_self_msg = files_i18n::text_untracked("drop-into-self");
        let no_files_msg = files_i18n::text_untracked("drop-no-local-files");
        let busy_msg = files_i18n::text_untracked("file-operation-busy");

        // 1. Drop folder into itself -> silent no-op (no error toast).
        browser.0.notice.set(None);
        let (settled, handle) = make_handle();
        browser.handle_external_file_drop(
            folder_a.clone(),
            ExternalFileDrop {
                paths: vec![folder_a.clone()],
                mime_types: vec!["text/uri-list".to_owned()],
                payload: None,
                action: Some(DragAction::Move),
                position: (0.0, 0.0),
                handle: Some(handle),
            },
        );
        assert_eq!(settled.load(Ordering::Relaxed), 2);
        assert_eq!(browser.0.notice.get_untracked(), None);

        // 2. Drop folder into descendant subfolder -> rejected + localized notice.
        browser.0.notice.set(None);
        let (settled, handle) = make_handle();
        browser.handle_external_file_drop(
            folder_sub.clone(),
            ExternalFileDrop {
                paths: vec![folder_a.clone()],
                mime_types: vec!["text/uri-list".to_owned()],
                payload: None,
                action: Some(DragAction::Copy),
                position: (0.0, 0.0),
                handle: Some(handle),
            },
        );
        assert_eq!(settled.load(Ordering::Relaxed), 2);
        assert_eq!(browser.0.notice.get_untracked(), Some(into_self_msg));

        // 3. Drop with empty local paths -> rejected + localized notice.
        browser.0.notice.set(None);
        let (settled, handle) = make_handle();
        browser.handle_external_file_drop(
            folder_a.clone(),
            ExternalFileDrop {
                paths: Vec::new(),
                mime_types: vec!["text/uri-list".to_owned()],
                payload: None,
                action: Some(DragAction::Copy),
                position: (0.0, 0.0),
                handle: Some(handle),
            },
        );
        assert_eq!(settled.load(Ordering::Relaxed), 2);
        assert_eq!(browser.0.notice.get_untracked(), Some(no_files_msg));

        // 4. Move (or unnegotiated default) file into its exact same parent folder -> silent no-op.
        for action in [Some(DragAction::Move), None] {
            browser.0.notice.set(None);
            let (settled, handle) = make_handle();
            browser.handle_external_file_drop(
                home.clone(),
                ExternalFileDrop {
                    paths: vec![note.clone()],
                    mime_types: vec!["text/uri-list".to_owned()],
                    payload: None,
                    action,
                    position: (0.0, 0.0),
                    handle: Some(handle),
                },
            );
            assert_eq!(settled.load(Ordering::Relaxed), 2);
            assert_eq!(browser.0.notice.get_untracked(), None);
        }

        // 5. Drop valid file while another file operation is running -> busy notice.
        let _cancel = crate::pages::workspace::operations::Lifecycle(&browser)
            .begin_operation("busy")
            .expect("start synthetic busy operation");
        browser.0.notice.set(None);
        let (settled, handle) = make_handle();
        browser.handle_external_file_drop(
            folder_a.clone(),
            ExternalFileDrop {
                paths: vec![note.clone()],
                mime_types: vec!["text/uri-list".to_owned()],
                payload: None,
                action: Some(DragAction::Move),
                position: (0.0, 0.0),
                handle: Some(handle),
            },
        );
        assert_eq!(settled.load(Ordering::Relaxed), 2);
        assert_eq!(browser.0.notice.get_untracked(), Some(busy_msg));
        crate::pages::workspace::operations::Lifecycle(&browser).end_operation();

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(960.0, 640.0)
        .with_renderer(Box::new(|_: &Arc<dyn Surface>, target| {
            let mut sink = Sink::default();
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let scope = bg_scope.clone();
            let app = Gds::install(scope.clone());
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::Chinese).expect("Chinese catalog"));
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
            let browser = Browser::new(
                LaunchOptions {
                    places: Ok(Places::default()),
                    start: start.clone(),
                    home: start.clone(),
                    picker: None,
                },
                volumes::Service::new(scope),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("external drop failure notice test ran");
}

#[test]
fn native_wayland_hover_reject_then_cancel_reports_into_self_notice() {
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use gds::app::Gds;
    use gds::i18n::Language;
    use gds::service::task_manager::Supervisor;
    use zgui::{
        app::Fonts,
        geom::{CssPx, DevicePx, Point, Size},
        platform::{AppHandler, DragEvent, PlatformError, Surface, SurfaceEvent},
        prelude::*,
        runtime::AppError,
    };
    use zgui_platform_headless::Harness;

    use super::coordinator::{clear_pending_drag_rejection, coordinator_for};
    use crate::entities::location::{places::Places, volumes};
    use crate::entities::preferences;
    use crate::pages::workspace::{shell::Browser, state::LaunchOptions};
    use crate::shared::i18n as files_i18n;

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

    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    let folder_a = home.join("FolderA");
    let folder_sub = folder_a.join("Sub");
    let note = home.join("note.txt");
    std::fs::create_dir_all(&folder_sub).expect("create FolderA/Sub");
    std::fs::write(&note, b"hi").expect("create note.txt");

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let start = home.clone();
    let qa_sub = folder_sub.clone();

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(960.0),
            DevicePx(640.0),
        )));
        harness.settle(16);

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        let deadline = Instant::now() + Duration::from_secs(3);
        while browser.read_untracked(|state| state.tab().rows.is_empty()) {
            assert!(Instant::now() < deadline, "timed out waiting for rows");
            harness.advance(Duration::from_millis(25));
            harness.pump();
            std::thread::sleep(Duration::from_millis(10));
        }
        harness.settle(8);

        let coord = coordinator_for(&browser);
        let center_of = |node: NodeRef| {
            let bounds = node.window_bounds().expect("node bounds");
            let scale = node.scale().max(0.01);
            Point::new(
                CssPx((bounds.origin.x.0 + bounds.size.width.0 * 0.5) / scale),
                CssPx((bounds.origin.y.0 + bounds.size.height.0 * 0.5) / scale),
            )
        };
        let folder_center = center_of(
            coord
                .folder_target_node(&folder_a)
                .expect("FolderA drop target registered"),
        );
        let sub_center = center_of(
            coord
                .folder_target_node(&folder_sub)
                .expect("FolderA/Sub quick-access drop target registered"),
        );
        let surface = harness.platform().offscreens()[0].clone();

        // 1. Hovering FolderA over FolderA itself rejects silently: Leave + Cancelled must NOT
        // show an error notice because dropping onto the source/current folder is a silent no-op.
        let session_self = DragSessionId::new(10);
        let offer_self = DragOfferId::new(20);
        clear_pending_drag_rejection();
        browser.0.notice.set(None);
        coord.begin_native_drag(&browser, session_self, vec![folder_a.clone()], true);
        assert!(browser.0.native_drag_active.get());

        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: offer_self,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: folder_center,
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(offer_self, DragDecision::reject())]
        );

        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Left { offer: offer_self }));
        harness.deliver_to_first(SurfaceEvent::DragSource(DragSourceEvent::Cancelled {
            session: session_self,
        }));
        harness.settle(4);
        assert!(!browser.0.native_drag_active.get());
        assert_eq!(browser.0.notice.get_untracked(), None);

        // 2. Hovering FolderA over its strict descendant FolderA/Sub rejects AND Leave + Cancelled
        // surfaces the localized drop-into-self notice.
        let session_1 = DragSessionId::new(11);
        let offer_1 = DragOfferId::new(21);
        clear_pending_drag_rejection();
        browser.0.notice.set(None);
        coord.begin_native_drag(&browser, session_1, vec![folder_a.clone()], true);

        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: offer_1,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: sub_center,
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(offer_1, DragDecision::reject())]
        );

        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Left { offer: offer_1 }));
        harness.deliver_to_first(SurfaceEvent::DragSource(DragSourceEvent::Cancelled {
            session: session_1,
        }));
        harness.settle(4);
        assert!(!browser.0.native_drag_active.get());
        assert_eq!(
            browser.0.notice.get_untracked(),
            Some(files_i18n::text_untracked("drop-into-self"))
        );

        // 3. Hovering FolderA/Sub (rejected) and then moving onto neutral chrome before release
        // must clear the rejection so normal cancellation stays silent.
        let session_2 = DragSessionId::new(12);
        let offer_2 = DragOfferId::new(22);
        browser.0.notice.set(None);
        coord.begin_native_drag(&browser, session_2, vec![folder_a.clone()], true);

        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: offer_2,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: sub_center,
        }));
        harness.settle(4);
        let _ = surface.take_drag_responses();
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Moved {
            offer: offer_2,
            position: Point::new(CssPx(500.0), CssPx(10.0)),
        }));
        harness.settle(4);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Left { offer: offer_2 }));
        harness.deliver_to_first(SurfaceEvent::DragSource(DragSourceEvent::Cancelled {
            session: session_2,
        }));
        harness.settle(4);
        assert_eq!(browser.0.notice.get_untracked(), None);

        // 4. Dragging note.txt into its current folder background negotiates quietly and dropping
        // completes as a silent no-op without modifying the file or reporting an error.
        let session_3 = DragSessionId::new(13);
        let offer_3 = DragOfferId::new(23);
        browser.0.notice.set(None);
        coord.begin_native_drag(&browser, session_3, vec![note.clone()], false);
        let bg_point = Point::new(CssPx(700.0), CssPx(520.0));
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: offer_3,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: bg_point,
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(
                offer_3,
                DragDecision::accept(
                    "text/uri-list",
                    DragActions::COPY | DragActions::MOVE,
                    Some(DragAction::Move),
                ),
            )]
        );
        let settled = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let settled_cb = Arc::clone(&settled);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer: offer_3,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: vec![note.clone()],
            payload: None,
            position: bg_point,
            handle: DropHandle::new(move |ok| {
                settled_cb.store(if ok { 1 } else { 2 }, std::sync::atomic::Ordering::Relaxed);
            }),
        }));
        harness.deliver_to_first(SurfaceEvent::DragSource(DragSourceEvent::Dropped {
            session: session_3,
            action: Some(DragAction::Move),
        }));
        harness.deliver_to_first(SurfaceEvent::DragSource(DragSourceEvent::Cancelled {
            session: session_3,
        }));
        harness.settle(4);
        assert_eq!(settled.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert_eq!(browser.0.notice.get_untracked(), None);
        assert!(note.exists());

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(960.0, 640.0)
        .with_renderer(Box::new(|_: &Arc<dyn Surface>, target| {
            let mut sink = Sink::default();
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let scope = bg_scope.clone();
            let app = Gds::install(scope.clone());
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::Chinese).expect("Chinese catalog"));
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
            let mut places = Places::default();
            places.add_quick_access(crate::entities::location::Location::from(qa_sub.as_path()));
            let browser = Browser::new(
                LaunchOptions {
                    places: Ok(places),
                    start: start.clone(),
                    home: start.clone(),
                    picker: None,
                },
                volumes::Service::new(scope),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("native wayland hover-reject cancel test ran");
}

#[test]
fn resolve_list_gap_handles_edges_gaps_pins_and_empty_lists() {
    use super::coordinator::{
        CssRect, GapIndicator, QUICK_ACCESS_GAP_EDGE_BAND, SidebarGapSection, SidebarGapTarget,
        TAB_GAP_EDGE_BAND, resolve_list_gap,
    };

    let container = CssRect {
        left: 10.0,
        top: 40.0,
        width: 200.0,
        height: 260.0,
    };

    // Empty list yields a Section highlight at min_index.
    assert_eq!(
        resolve_list_gap(
            SidebarGapSection::QuickAccess,
            container,
            &[],
            (100.0, 80.0),
            QUICK_ACCESS_GAP_EDGE_BAND,
            0,
        ),
        Some(SidebarGapTarget {
            section: SidebarGapSection::QuickAccess,
            index: 0,
            indicator: GapIndicator::Section,
        })
    );
    // Outside container returns None.
    assert_eq!(
        resolve_list_gap(
            SidebarGapSection::Tabs,
            container,
            &[],
            (5.0, 80.0),
            TAB_GAP_EDGE_BAND,
            0,
        ),
        None
    );

    let rows = vec![
        CssRect {
            left: 16.0,
            top: 44.0,
            width: 188.0,
            height: 44.0,
        },
        CssRect {
            left: 16.0,
            top: 92.0,
            width: 188.0,
            height: 44.0,
        },
        CssRect {
            left: 16.0,
            top: 140.0,
            width: 188.0,
            height: 44.0,
        },
    ];

    // Row center returns None so files can drop into the row folder.
    assert_eq!(
        resolve_list_gap(
            SidebarGapSection::Tabs,
            container,
            &rows,
            (100.0, 66.0),
            TAB_GAP_EDGE_BAND,
            0,
        ),
        None
    );

    // Literal 4px gap between row 0 (bottom 88) and row 1 (top 92) -> slot 1.
    let mid_gap = resolve_list_gap(
        SidebarGapSection::Tabs,
        container,
        &rows,
        (100.0, 90.0),
        TAB_GAP_EDGE_BAND,
        0,
    )
    .expect("gap between row 0 and 1");
    assert_eq!(mid_gap.index, 1);
    assert!(matches!(mid_gap.indicator, GapIndicator::Line { .. }));

    // Top/bottom edge bands resolve to the adjacent slots when edge_band > 0.
    assert_eq!(
        resolve_list_gap(
            SidebarGapSection::Tabs,
            container,
            &rows,
            (100.0, 46.0),
            TAB_GAP_EDGE_BAND,
            0,
        )
        .map(|g| g.index),
        Some(0)
    );
    assert_eq!(
        resolve_list_gap(
            SidebarGapSection::Tabs,
            container,
            &rows,
            (100.0, 86.0),
            TAB_GAP_EDGE_BAND,
            0,
        )
        .map(|g| g.index),
        Some(1)
    );

    // When edge_band == 0 (non-directory), row edges stay owned by the row while literal gap hits.
    assert_eq!(
        resolve_list_gap(
            SidebarGapSection::Tabs,
            container,
            &rows,
            (100.0, 46.0),
            0.0,
            0,
        ),
        None
    );
    assert_eq!(
        resolve_list_gap(
            SidebarGapSection::Tabs,
            container,
            &rows,
            (100.0, 90.0),
            0.0,
            0,
        )
        .map(|g| g.index),
        Some(1)
    );

    // Pinned-tab boundary (min_index = 2): edges on row 0 and top of row 1 do not steal drops,
    // bottom edge of row 1 (last pinned tab) targets slot 2, and gap between pinned tabs clamps.
    assert_eq!(
        resolve_list_gap(
            SidebarGapSection::Tabs,
            container,
            &rows,
            (100.0, 46.0),
            TAB_GAP_EDGE_BAND,
            2,
        ),
        None
    );
    assert_eq!(
        resolve_list_gap(
            SidebarGapSection::Tabs,
            container,
            &rows,
            (100.0, 86.0),
            TAB_GAP_EDGE_BAND,
            2,
        ),
        None
    );
    assert_eq!(
        resolve_list_gap(
            SidebarGapSection::Tabs,
            container,
            &rows,
            (100.0, 94.0),
            TAB_GAP_EDGE_BAND,
            2,
        ),
        None
    );
    assert_eq!(
        resolve_list_gap(
            SidebarGapSection::Tabs,
            container,
            &rows,
            (100.0, 134.0),
            TAB_GAP_EDGE_BAND,
            2,
        )
        .map(|g| g.index),
        Some(2)
    );
    assert_eq!(
        resolve_list_gap(
            SidebarGapSection::Tabs,
            container,
            &rows,
            (100.0, 90.0),
            TAB_GAP_EDGE_BAND,
            2,
        )
        .map(|g| g.index),
        Some(2)
    );

    // Empty space below the last row appends at rows.len().
    assert_eq!(
        resolve_list_gap(
            SidebarGapSection::Tabs,
            container,
            &rows,
            (100.0, 240.0),
            TAB_GAP_EDGE_BAND,
            2,
        )
        .map(|g| g.index),
        Some(3)
    );
}

#[test]
fn sidebar_gap_drops_add_quick_access_open_tabs_and_reject_non_directories() {
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU8, Ordering};

    use gds::app::Gds;
    use gds::i18n::Language;
    use gds::service::task_manager::Supervisor;
    use zgui::{
        app::Fonts,
        geom::{CssPx, DevicePx, Point, Size},
        platform::{AppHandler, DragEvent, PlatformError, Surface, SurfaceEvent},
        prelude::*,
        runtime::AppError,
    };
    use zgui_platform_headless::Harness;

    use super::coordinator::{CssRect, GapIndicator, SidebarGapSection, coordinator_for};
    use crate::entities::location::{Location, places::Places, volumes};
    use crate::entities::preferences;
    use crate::pages::workspace::{
        navigation::{Navigator, QuickAccess},
        shell::Browser,
        state::LaunchOptions,
    };
    use crate::shared::i18n as files_i18n;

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

    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    let dir_a = home.join("DirA");
    let dir_b = home.join("DirB");
    let dir_c = home.join("DirC");
    let dir_d = home.join("DirD");
    let note = home.join("note.txt");
    for dir in [&dir_a, &dir_b, &dir_c, &dir_d] {
        std::fs::create_dir_all(dir).expect("create test directory");
    }
    std::fs::write(&note, b"hello").expect("create note.txt");

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let start = home.clone();
    let initial_qa_a = dir_a.clone();
    let initial_qa_b = dir_b.clone();

    let make_handle = || {
        let state = Arc::new(AtomicU8::new(0));
        let cb = Arc::clone(&state);
        let handle = DropHandle::new(move |ok| {
            cb.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
        });
        (state, handle)
    };

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(960.0),
            DevicePx(640.0),
        )));
        harness.settle(16);

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        Navigator(&browser).new_tab(Some(Location::from(dir_a.as_path())));
        harness.settle(12);

        let coord = coordinator_for(&browser);
        let surface = harness.platform().offscreens()[0].clone();

        // 1. Quick Access gap between DirA and DirB accepts a directory and inserts at index 1.
        let qa0 = CssRect::from_node(
            &coord
                .quick_access_row_node(&dir_a)
                .expect("DirA quick-access row"),
        )
        .expect("DirA quick-access rect");
        let qa1 = CssRect::from_node(
            &coord
                .quick_access_row_node(&dir_b)
                .expect("DirB quick-access row"),
        )
        .expect("DirB quick-access rect");
        let qa_gap = Point::new(
            CssPx(qa0.left + qa0.width * 0.5),
            CssPx((qa0.bottom() + qa1.top) * 0.5),
        );

        let wait_settled =
            |harness: &mut Harness<Box<dyn AppHandler>>, settled: &Arc<AtomicU8>| -> u8 {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
                while settled.load(Ordering::Relaxed) == 0 {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "timed out waiting for async drop validation to settle"
                    );
                    harness.advance(std::time::Duration::from_millis(10));
                    harness.pump();
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                harness.settle(4);
                settled.load(Ordering::Relaxed)
            };

        let s1 = DragSessionId::new(101);
        let o1 = DragOfferId::new(201);
        coord.begin_native_drag(&browser, s1, vec![dir_c.clone()], true);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: o1,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: qa_gap,
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(
                o1,
                DragDecision::accept("text/uri-list", DragActions::COPY, Some(DragAction::Copy)),
            )]
        );
        let active_gap = coord
            .sidebar_gap_signal()
            .get_untracked()
            .expect("quick-access gap highlighted");
        assert_eq!(active_gap.section, SidebarGapSection::QuickAccess);
        assert_eq!(active_gap.index, 1);
        assert!(matches!(active_gap.indicator, GapIndicator::Line { .. }));

        let (settled, handle) = make_handle();
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer: o1,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Copy),
            paths: vec![dir_c.clone()],
            payload: None,
            position: qa_gap,
            handle,
        }));
        harness.deliver_to_first(SurfaceEvent::DragSource(DragSourceEvent::Finished {
            session: s1,
            action: Some(DragAction::Copy),
        }));
        harness.settle(8);
        assert_eq!(settled.load(Ordering::Relaxed), 1);
        assert_eq!(coord.sidebar_gap_signal().get_untracked(), None);
        assert_eq!(
            QuickAccess(&browser).quick_access_paths_untracked(),
            vec![dir_a.clone(), dir_c.clone(), dir_b.clone()]
        );

        // 2. Non-directory (file or mixed) dragged into Quick Access gap is rejected on hover and drop.
        // Recompute the gap midpoint because adding DirC grew the bottom-anchored footer upward.
        let qa0 = CssRect::from_node(
            &coord
                .quick_access_row_node(&dir_a)
                .expect("DirA quick-access row after insert"),
        )
        .expect("DirA quick-access rect after insert");
        let qa_c = CssRect::from_node(
            &coord
                .quick_access_row_node(&dir_c)
                .expect("DirC quick-access row after insert"),
        )
        .expect("DirC quick-access rect after insert");
        let qa_gap = Point::new(
            CssPx(qa0.left + qa0.width * 0.5),
            CssPx((qa0.bottom() + qa_c.top) * 0.5),
        );

        let s2 = DragSessionId::new(102);
        let o2 = DragOfferId::new(202);
        coord.begin_native_drag(&browser, s2, vec![note.clone()], false);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: o2,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: qa_gap,
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(o2, DragDecision::reject())]
        );
        assert_eq!(coord.sidebar_gap_signal().get_untracked(), None);

        let (settled, handle) = make_handle();
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer: o2,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Copy),
            paths: vec![note.clone()],
            payload: None,
            position: qa_gap,
            handle,
        }));
        harness.deliver_to_first(SurfaceEvent::DragSource(DragSourceEvent::Cancelled {
            session: s2,
        }));
        harness.settle(4);
        assert_eq!(settled.load(Ordering::Relaxed), 2);
        assert_eq!(
            QuickAccess(&browser).quick_access_paths_untracked(),
            vec![dir_a.clone(), dir_c.clone(), dir_b.clone()]
        );

        let o2_mixed = DragOfferId::new(203);
        let (settled, handle) = make_handle();
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer: o2_mixed,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Copy),
            paths: vec![dir_d.clone(), note.clone()],
            payload: None,
            position: qa_gap,
            handle,
        }));
        assert_eq!(wait_settled(&mut harness, &settled), 2);
        assert_eq!(
            QuickAccess(&browser).quick_access_paths_untracked(),
            vec![dir_a.clone(), dir_c.clone(), dir_b.clone()]
        );

        // 3. Empty Quick Access section accepts directories with a section highlight and rejects files.
        for path in [&dir_a, &dir_c, &dir_b] {
            QuickAccess(&browser).remove_quick_access(path);
        }
        harness.settle(8);
        let qa_zone = CssRect::from_node(
            &coord
                .quick_access_zone_node()
                .expect("quick-access zone node"),
        )
        .expect("quick-access zone rect");
        let qa_empty_center = Point::new(
            CssPx(qa_zone.left + qa_zone.width * 0.5),
            CssPx(qa_zone.top + qa_zone.height * 0.5),
        );

        let s3_file = DragSessionId::new(103);
        let o3_file = DragOfferId::new(204);
        coord.begin_native_drag(&browser, s3_file, vec![note.clone()], false);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: o3_file,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: qa_empty_center,
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(o3_file, DragDecision::reject())]
        );
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Left { offer: o3_file }));
        harness.deliver_to_first(SurfaceEvent::DragSource(DragSourceEvent::Cancelled {
            session: s3_file,
        }));
        harness.settle(4);

        let s3_dir = DragSessionId::new(104);
        let o3_dir = DragOfferId::new(205);
        coord.begin_native_drag(&browser, s3_dir, vec![dir_c.clone()], true);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: o3_dir,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: qa_empty_center,
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(
                o3_dir,
                DragDecision::accept("text/uri-list", DragActions::COPY, Some(DragAction::Copy)),
            )]
        );
        let empty_gap = coord
            .sidebar_gap_signal()
            .get_untracked()
            .expect("empty quick-access section highlighted");
        assert_eq!(empty_gap.section, SidebarGapSection::QuickAccess);
        assert_eq!(empty_gap.index, 0);
        assert_eq!(empty_gap.indicator, GapIndicator::Section);

        let (settled, handle) = make_handle();
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer: o3_dir,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Copy),
            paths: vec![dir_c.clone()],
            payload: None,
            position: qa_empty_center,
            handle,
        }));
        harness.deliver_to_first(SurfaceEvent::DragSource(DragSourceEvent::Finished {
            session: s3_dir,
            action: Some(DragAction::Copy),
        }));
        harness.settle(8);
        assert_eq!(settled.load(Ordering::Relaxed), 1);
        assert_eq!(
            QuickAccess(&browser).quick_access_paths_untracked(),
            vec![dir_c.clone()]
        );

        // 4. Tabs gap between Tab 0 (home) and Tab 1 (DirA) opens a new tab for DirD at index 1.
        let tab_ids: Vec<u64> =
            browser.read_untracked(|state| state.tabs.iter().map(|tab| tab.id).collect());
        assert_eq!(tab_ids.len(), 2);
        let tab0 = CssRect::from_node(&coord.tab_node(tab_ids[0]).expect("tab 0 node"))
            .expect("tab 0 rect");
        let tab1 = CssRect::from_node(&coord.tab_node(tab_ids[1]).expect("tab 1 node"))
            .expect("tab 1 rect");
        let tab_gap = Point::new(
            CssPx(tab0.left + tab0.width * 0.5),
            CssPx((tab0.bottom() + tab1.top) * 0.5),
        );

        let s4 = DragSessionId::new(105);
        let o4 = DragOfferId::new(206);
        coord.begin_native_drag(&browser, s4, vec![dir_d.clone()], true);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: o4,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: tab_gap,
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(
                o4,
                DragDecision::accept("text/uri-list", DragActions::COPY, Some(DragAction::Copy)),
            )]
        );
        let active_tab_gap = coord
            .sidebar_gap_signal()
            .get_untracked()
            .expect("tabs gap highlighted");
        assert_eq!(active_tab_gap.section, SidebarGapSection::Tabs);
        assert_eq!(active_tab_gap.index, 1);
        assert!(matches!(
            active_tab_gap.indicator,
            GapIndicator::Line { .. }
        ));

        let (settled, handle) = make_handle();
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer: o4,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Copy),
            paths: vec![dir_d.clone()],
            payload: None,
            position: tab_gap,
            handle,
        }));
        harness.deliver_to_first(SurfaceEvent::DragSource(DragSourceEvent::Finished {
            session: s4,
            action: Some(DragAction::Copy),
        }));
        harness.settle(10);
        assert_eq!(settled.load(Ordering::Relaxed), 1);
        let (tab_paths, active_idx) = browser.read_untracked(|state| {
            let paths = state
                .tabs
                .iter()
                .map(|tab| tab.navigation.path().map(Path::to_path_buf))
                .collect::<Vec<_>>();
            (paths, state.active)
        });
        assert_eq!(
            tab_paths,
            vec![Some(home.clone()), Some(dir_d.clone()), Some(dir_a.clone())]
        );
        assert_eq!(active_idx, 1);

        // 5. Pin Tab 0 and drop DirB on its bottom edge band -> inserts at index 1 (>= pinned_end).
        Navigator(&browser).toggle_pin(0);
        harness.settle(8);
        let pinned_tab0_id = browser.read_untracked(|state| state.tabs[0].id);
        let pinned_tab0 =
            CssRect::from_node(&coord.tab_node(pinned_tab0_id).expect("pinned tab 0"))
                .expect("pinned tab 0 rect");
        let pinned_bottom_edge = Point::new(
            CssPx(pinned_tab0.left + pinned_tab0.width * 0.5),
            CssPx(pinned_tab0.bottom() - 2.0),
        );
        let s5 = DragSessionId::new(106);
        let o5 = DragOfferId::new(207);
        coord.begin_native_drag(&browser, s5, vec![dir_b.clone()], true);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: o5,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: pinned_bottom_edge,
        }));
        harness.settle(4);
        let _ = surface.take_drag_responses();
        assert_eq!(
            coord.sidebar_gap_signal().get_untracked().map(|g| g.index),
            Some(1)
        );
        let (settled, handle) = make_handle();
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer: o5,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Copy),
            paths: vec![dir_b.clone()],
            payload: None,
            position: pinned_bottom_edge,
            handle,
        }));
        harness.deliver_to_first(SurfaceEvent::DragSource(DragSourceEvent::Finished {
            session: s5,
            action: Some(DragAction::Copy),
        }));
        harness.settle(10);
        assert_eq!(settled.load(Ordering::Relaxed), 1);
        let tabs_after_pin: Vec<(bool, Option<PathBuf>)> = browser.read_untracked(|state| {
            state
                .tabs
                .iter()
                .map(|tab| (tab.pinned, tab.navigation.path().map(Path::to_path_buf)))
                .collect()
        });
        assert_eq!(
            tabs_after_pin,
            vec![
                (true, Some(home.clone())),
                (false, Some(dir_b.clone())),
                (false, Some(dir_d.clone())),
                (false, Some(dir_a.clone())),
            ]
        );

        // 6. Non-directory dragged into Tabs gap is rejected; on a tab row's edge band, in-process
        // file drags keep targeting the tab folder instead of passing through to the gap.
        let tab0_rect = CssRect::from_node(&coord.tab_node(pinned_tab0_id).expect("tab 0 node"))
            .expect("tab 0 rect");
        let tab1_id = browser.read_untracked(|state| state.tabs[1].id);
        let tab1_rect =
            CssRect::from_node(&coord.tab_node(tab1_id).expect("tab 1 node")).expect("tab 1 rect");
        let tab_gap = Point::new(
            CssPx(tab0_rect.left + tab0_rect.width * 0.5),
            CssPx((tab0_rect.bottom() + tab1_rect.top) * 0.5),
        );
        let tab1_top_edge = Point::new(
            CssPx(tab1_rect.left + tab1_rect.width * 0.5),
            CssPx(tab1_rect.top + 2.0),
        );

        let s6 = DragSessionId::new(107);
        let o6 = DragOfferId::new(208);
        coord.begin_native_drag(&browser, s6, vec![note.clone()], false);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: o6,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: tab_gap,
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(o6, DragDecision::reject())]
        );
        assert_eq!(coord.sidebar_gap_signal().get_untracked(), None);

        // Moving the same file onto Tab 1's top edge band targets Tab 1 as a folder (not gap).
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Moved {
            offer: o6,
            position: tab1_top_edge,
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(
                o6,
                DragDecision::accept(
                    "text/uri-list",
                    DragActions::COPY | DragActions::MOVE,
                    Some(DragAction::Move),
                ),
            )]
        );
        assert_eq!(coord.sidebar_gap_signal().get_untracked(), None);

        // Dropping a non-directory onto the literal tab gap rejects and leaves tab count unchanged.
        let (settled, handle) = make_handle();
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer: o6,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Copy),
            paths: vec![note.clone()],
            payload: None,
            position: tab_gap,
            handle,
        }));
        harness.deliver_to_first(SurfaceEvent::DragSource(DragSourceEvent::Cancelled {
            session: s6,
        }));
        harness.settle(4);
        assert_eq!(settled.load(Ordering::Relaxed), 2);
        assert_eq!(browser.read_untracked(|state| state.tabs.len()), 4);

        // 7. External Wayland drag (empty paths on hover) over Tab 1's top edge band shows the gap
        // indicator and rejects on drop if the payload turns out to be a file — without moving the
        // file into Tab 1's folder.
        let o7 = DragOfferId::new(209);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: o7,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: Vec::new(),
            position: tab1_top_edge,
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(
                o7,
                DragDecision::accept("text/uri-list", DragActions::COPY, Some(DragAction::Copy)),
            )]
        );
        assert_eq!(
            coord
                .sidebar_gap_signal()
                .get_untracked()
                .map(|g| g.section),
            Some(SidebarGapSection::Tabs)
        );
        let (settled, handle) = make_handle();
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer: o7,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY | DragActions::MOVE,
            action: Some(DragAction::Move),
            paths: vec![note.clone()],
            payload: None,
            position: tab1_top_edge,
            handle,
        }));
        assert_eq!(wait_settled(&mut harness, &settled), 2);
        assert_eq!(browser.read_untracked(|state| state.tabs.len()), 4);
        assert!(note.exists());
        assert!(!dir_b.join("note.txt").exists());

        // 8. External directory drop (no in-process drag session) accepts hover tentatively without
        // UI-thread stat probes, validates asynchronously on drop, adds Quick Access, and completes.
        let o8 = DragOfferId::new(210);
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Entered {
            offer: o8,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY,
            action: Some(DragAction::Copy),
            paths: vec![dir_d.clone()],
            position: qa_empty_center,
        }));
        harness.settle(4);
        assert_eq!(
            surface.take_drag_responses(),
            vec![(
                o8,
                DragDecision::accept("text/uri-list", DragActions::COPY, Some(DragAction::Copy)),
            )]
        );
        let (settled, handle) = make_handle();
        harness.deliver_to_first(SurfaceEvent::Drag(DragEvent::Dropped {
            offer: o8,
            mime_types: vec!["text/uri-list".to_owned()],
            source_actions: DragActions::COPY,
            action: Some(DragAction::Copy),
            paths: vec![dir_d.clone()],
            payload: None,
            position: qa_empty_center,
            handle,
        }));
        assert_eq!(wait_settled(&mut harness, &settled), 1);
        assert!(
            QuickAccess(&browser)
                .quick_access_paths_untracked()
                .contains(&dir_d)
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(960.0, 640.0)
        .with_renderer(Box::new(|_: &Arc<dyn Surface>, target| {
            let mut sink = Sink::default();
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let scope = bg_scope.clone();
            let app = Gds::install(scope.clone());
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::Chinese).expect("Chinese catalog"));
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
            let mut places = Places::default();
            places.add_quick_access(Location::from(initial_qa_a.as_path()));
            places.add_quick_access(Location::from(initial_qa_b.as_path()));
            let browser = Browser::new(
                LaunchOptions {
                    places: Ok(places),
                    start: start.clone(),
                    home: start.clone(),
                    picker: None,
                },
                volumes::Service::new(scope),
                Rc::new(|_| {}),
            );
            *slot_for_view.borrow_mut() = Some(browser.clone());
            browser.view()
        })
        .expect("sidebar gap drop integration test ran");
}

#[test]
fn dragged_tab_ghost_adapts_to_expanded_and_collapsed_sidebar() {
    use gds::appearance::tokens::{COLLAPSED_SIDEBAR_WIDTH, SIDEBAR_PADDING, SIDEBAR_WIDTH};
    use gds::ui::{IconName, sidebar::SidebarPresentation};
    use zgui::{
        app::Fonts,
        geom::{DevicePx, Size},
        platform::{AppHandler, PlatformError, Surface, SurfaceEvent},
        prelude::*,
        reactive::RwSignal,
        runtime::AppError,
        view,
    };
    use zgui_platform_headless::Harness;

    use super::{
        coordinator::TabDragPreview,
        sidebar::{DraggedTabGhostProps, last_tab_ghost_node},
    };
    use crate::pages::workspace::projection::geometry::TAB_HEIGHT;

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

    let presentation_slot: std::rc::Rc<
        std::cell::RefCell<Option<RwSignal<SidebarPresentation, LocalStorage>>>,
    > = std::rc::Rc::new(std::cell::RefCell::new(None));
    let pres_view = std::rc::Rc::clone(&presentation_slot);
    let pres_driver = std::rc::Rc::clone(&presentation_slot);

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(400.0),
            DevicePx(240.0),
        )));
        harness.settle(8);

        let ghost_ref = last_tab_ghost_node().expect("tab ghost node recorded");
        let expanded_rect = ghost_ref
            .window_bounds()
            .expect("expanded tab ghost must have layout bounds");
        let expected_expanded = SIDEBAR_WIDTH - 2.0 * SIDEBAR_PADDING;
        assert!(
            (expanded_rect.size.width.0 - expected_expanded).abs() < 1.0,
            "expected expanded ghost width ~{expected_expanded}, got {}",
            expanded_rect.size.width.0
        );
        assert!(
            (expanded_rect.size.height.0 - TAB_HEIGHT).abs() < 1.0,
            "expected ghost height ~{TAB_HEIGHT}, got {}",
            expanded_rect.size.height.0
        );

        // Switch sidebar presentation to collapsed -> ghost shrinks to collapsed icon width.
        pres_driver
            .borrow()
            .expect("presentation signal initialized")
            .set(SidebarPresentation::from_collapsed(true));
        harness.settle(8);

        let collapsed_rect = ghost_ref
            .window_bounds()
            .expect("collapsed tab ghost must have layout bounds");
        let expected_collapsed = COLLAPSED_SIDEBAR_WIDTH - 2.0 * SIDEBAR_PADDING;
        assert!(
            (collapsed_rect.size.width.0 - expected_collapsed).abs() < 1.0,
            "expected collapsed ghost width ~{expected_collapsed}, got {}",
            collapsed_rect.size.width.0
        );
        assert!(
            (collapsed_rect.size.height.0 - TAB_HEIGHT).abs() < 1.0,
            "expected collapsed ghost height ~{TAB_HEIGHT}, got {}",
            collapsed_rect.size.height.0
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(400.0, 240.0)
        .with_renderer(Box::new(|_: &Arc<dyn Surface>, target| {
            let mut sink = Sink::default();
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            crate::pages::workspace::shell::chrome::install_chrome_stylesheets();

            let pres = RwSignal::new_local(SidebarPresentation::from_collapsed(false));
            *pres_view.borrow_mut() = Some(pres);
            let pos = Signal::stored_local((120.0, 80.0));
            let preview = TabDragPreview {
                id: 1,
                pinned: true,
                selected: true,
                icon: IconName::Folder,
                title: "Projects".to_owned(),
                detail_path: "/home/atlas/Projects".to_owned(),
                grab_offset: (18.0, 22.0),
            };
            view! {
                box(style:width = "400px", style:height = "240px") {
                    DraggedTabGhost(
                        preview = preview,
                        position = pos,
                        presentation = pres.read_only().into(),
                    )
                }
            }
        })
        .expect("tab ghost presentation test ran");
}

#[cfg(feature = "files-e2e")]
#[test]
fn offscreen_file_drag_card_renders_fixed_width_single_three_and_overflow_variants() {
    use std::rc::Rc;

    use gds::ui::drag::{DragCardSurfaceProps, render_drag_card_icon};
    use zgui::{
        app::Fonts,
        geom::{DevicePx, Size},
        platform::{AppHandler, PlatformError, SurfaceEvent},
        prelude::*,
        render::{RenderTarget, Renderer},
        runtime::AppError,
        view,
    };
    use zgui_platform_headless::Harness;
    use zgui_render_wgpu::{SharedGraphics, wgpu};

    use super::{coordinator::DragItem, files::render_file_drag_card_body};
    use crate::entities::file::ui::FileIcon;

    let graphics = SharedGraphics::new();
    if graphics.open_gpu().is_err() {
        return;
    }
    let window_graphics = graphics.clone();
    let offscreen_graphics = graphics;

    let handle_slot: Rc<RefCell<Option<WindowHandle>>> = Rc::default();
    let handle_view = Rc::clone(&handle_slot);
    let handle_driver = Rc::clone(&handle_slot);

    let item = |name: &str, kind: EntryKind| DragItem {
        path: PathBuf::from(format!("/tmp/{name}")),
        name: name.to_owned(),
        icon: FileIcon::for_entry(&Entry::new(
            PathBuf::from(format!("/tmp/{name}")),
            name.into(),
            kind,
            Some(1024),
            None,
            EntryDetails::default(),
        )),
        is_directory: kind == EntryKind::Directory,
    };

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(400.0),
            DevicePx(240.0),
        )));
        harness.settle(6);

        let window = handle_driver
            .borrow()
            .clone()
            .expect("window handle captured");

        let single = render_drag_card_icon(&window, || {
            let body = render_file_drag_card_body(
                1,
                vec![item("rongxiaogou-1.0-pc.zip", EntryKind::File)],
                None,
            );
            view! { DragCardSurface {{body}} }
        })
        .expect("single-item drag card rendered");

        let three = render_drag_card_icon(&window, || {
            let body = render_file_drag_card_body(
                3,
                vec![
                    item("alpha.txt", EntryKind::File),
                    item("Projects", EntryKind::Directory),
                    item("rongxiaogou-1.0-pc.zip", EntryKind::File),
                ],
                None,
            );
            view! { DragCardSurface {{body}} }
        })
        .expect("three-item drag card rendered");

        let five = render_drag_card_icon(&window, || {
            let body = render_file_drag_card_body(
                5,
                vec![
                    item(
                        "very-long-latin-file-name-that-overflows-with-ellipsis.tar.gz",
                        EntryKind::File,
                    ),
                    item(
                        "超长中文文件夹名称溢出自动显示省略号测试",
                        EntryKind::Directory,
                    ),
                    item("rongxiaogou-1.0-pc.zip", EntryKind::File),
                ],
                None,
            );
            view! { DragCardSurface {{body}} }
        })
        .expect("five-item overflow drag card rendered");

        // All variants share the exact fixed card width (+ symmetric horizontal shadow pad).
        assert_eq!(single.image.width(), three.image.width());
        assert_eq!(three.image.width(), five.image.width());
        // Height grows cleanly from 1 item -> 3 items (+ header) -> 5 items (+ ellipsis row).
        assert!(three.image.height() > single.image.height());
        assert!(five.image.height() > three.image.height());
        // Corner pixels stay transparent; card interior has opaque rasterised pixels.
        assert_eq!(single.image.rgba()[3], 0);
        assert!(
            five.image
                .rgba()
                .as_chunks::<4>()
                .0
                .iter()
                .any(|px| px[3] == 255)
        );

        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::system())
        .with_size(400.0, 240.0)
        .with_renderer(Box::new(move |_, target: RenderTarget| {
            let mut r = window_graphics.renderer_offscreen(
                target,
                wgpu::TextureFormat::Rgba8Unorm,
                false,
            )?;
            zgui_render_vector_vello::attach(&mut r, target.size);
            Ok::<_, AppError>(Box::new(r) as Box<dyn Renderer>)
        }))
        .with_offscreen_renderer(Box::new(move |target: RenderTarget| {
            let mut r = offscreen_graphics.renderer_offscreen(
                target,
                wgpu::TextureFormat::Rgba8Unorm,
                false,
            )?;
            zgui_render_vector_vello::attach(&mut r, target.size);
            Ok::<_, AppError>(Box::new(r) as Box<dyn Renderer>)
        }))
        .run_on(driver, move || {
            let gds = gds::app::Gds::install(gds::service::task_manager::Scope::default());
            gds.appearance().install_window_sheet();
            *handle_view.borrow_mut() = Some(use_window());
            view! { column() }
        })
        .expect("offscreen drag card test ran");
}
