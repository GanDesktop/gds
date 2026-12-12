use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{
    Arc, Condvar, Mutex, PoisonError,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use gds::app::Gds;
use gds::appearance::theme;
use gds::service::file_inspection::{ExternalThumbnailers, Kind, Source as InspectionSource};
use gds::service::task_manager::Supervisor;
use gds::ui::file_inspection::{Cache, Options};
use tokio::sync::oneshot;
use zgui::prelude::*;
use zgui::reactive::{FrameWaker, Mounted, Owner, TestWaker, flush, install, set_frame_waker};

use super::{
    DirectoryMeasurement, MultiDirSizeState, Properties, format_multi_dir_size,
    measure_local_directories,
};
use crate::entities::file::ui::{EntryPresentation, UNKNOWN_VALUE};
use crate::entities::preferences::{Preferences, Service as PreferencesService};

type BoxThumbFuture = Pin<Box<dyn Future<Output = Option<ExternalThumbnailers>> + Send>>;

#[derive(Default)]
struct NotifyWaker {
    wakes: Mutex<u64>,
    notify: Condvar,
}

impl FrameWaker for NotifyWaker {
    fn wake(&self) {
        let mut wakes = self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
        *wakes += 1;
        self.notify.notify_all();
    }
}

impl NotifyWaker {
    fn wait_until(&self, timeout: Duration, mut settled: impl FnMut() -> bool) {
        let deadline = Instant::now() + timeout;
        loop {
            let seen = *self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
            let outcome = flush();
            if settled() {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Properties state"
            );
            if outcome.needs_another_frame {
                continue;
            }
            let mut wakes = self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
            while *wakes == seen {
                let remaining = deadline
                    .checked_duration_since(Instant::now())
                    .expect("timed out waiting for Properties state");
                let (guard, wait_result) = self
                    .notify
                    .wait_timeout(wakes, remaining)
                    .unwrap_or_else(PoisonError::into_inner);
                wakes = guard;
                assert!(
                    !wait_result.timed_out() || *wakes != seen,
                    "timed out waiting for Properties state"
                );
            }
        }
    }
}

struct DropSignal {
    dropped: Arc<AtomicUsize>,
    tx: Option<oneshot::Sender<()>>,
}

impl Drop for DropSignal {
    fn drop(&mut self) {
        self.dropped.fetch_add(1, Ordering::SeqCst);
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(());
        }
    }
}

#[test]
fn standalone_properties_reconfigures_cache_in_place_and_retires_on_unmount() {
    let _ = install();
    let waker = Arc::new(NotifyWaker::default());
    set_frame_waker(waker.clone());
    let supervisor = Supervisor::new(false).expect("start test supervisor");
    let scope = supervisor.scope();
    let temp = tempfile::tempdir().expect("tempdir");
    let video_path = temp.path().join("sample.mp4");
    std::fs::write(&video_path, b"dummy mp4").expect("write dummy video");

    let (release_first_tx, release_first_rx) = oneshot::channel::<()>();
    let (first_done_tx, first_done_rx) = oneshot::channel::<()>();
    let (second_started_tx, second_started_rx) = oneshot::channel::<()>();
    let (second_dropped_tx, second_dropped_rx) = oneshot::channel::<()>();
    let second_dropped = Arc::new(AtomicUsize::new(0));

    let thumb_scope = scope.clone();
    let first_fut: BoxThumbFuture = Box::pin(async move {
        let _ = release_first_rx.await;
        let loaded = ExternalThumbnailers::load_in(
            &thumb_scope,
            Arc::default(),
            false,
            None,
            &tokio_util::sync::CancellationToken::new(),
        )
        .await
        .ok();
        let _ = first_done_tx.send(());
        loaded
    });
    let dropped_counter = Arc::clone(&second_dropped);
    let second_fut: BoxThumbFuture = Box::pin(async move {
        let _guard = DropSignal {
            dropped: dropped_counter,
            tx: Some(second_dropped_tx),
        };
        let _ = second_started_tx.send(());
        std::future::pending::<Option<ExternalThumbnailers>>().await
    });

    let queue: Arc<Mutex<VecDeque<BoxThumbFuture>>> =
        Arc::new(Mutex::new(VecDeque::from([first_fut, second_fut])));
    let loads = Arc::new(AtomicUsize::new(0));
    let loads_for_cb = Arc::clone(&loads);
    let queue_for_cb = Arc::clone(&queue);

    let root = Mounted::new();
    let props_slot: std::cell::RefCell<Option<(Properties, PreferencesService, Cache)>> =
        std::cell::RefCell::new(None);

    root.with(|| {
        let app = crate::entities::file::directory::MimeCatalog::install_fixture(Gds::install(
            scope.clone(),
        ));
        let mut initial = Preferences::default();
        initial.appearance.source = theme::Source::Builtin;
        initial.files.preview.cache_entries = 77;
        initial.files.preview.max_thumbnail_source_mib = 48;
        initial.files.preview.external_thumbnail_timeout_secs = 23;
        initial.thumbnailers.use_bwrap = false;
        app.appearance()
            .theme()
            .apply(&initial.appearance)
            .expect("initial theme");
        app.appearance()
            .theme()
            .configure_hot_reload(initial.appearance.clone());
        let prefs = PreferencesService::install(initial, &scope).expect("install preferences");

        let props = Properties::new_with_thumbnailer_loader(
            video_path.clone(),
            scope.clone(),
            move |_use_bwrap, _bwrap, _cancel| {
                loads_for_cb.fetch_add(1, Ordering::SeqCst);
                queue_for_cb
                    .lock()
                    .expect("queue lock")
                    .pop_front()
                    .expect("queued loader future")
            },
        );
        flush();

        // Keep a handle to the initial Cache to prove updates reconfigure it in place.
        let initial_cache = props.0.cache.clone();
        let initial_opts = initial_cache.options();
        assert_eq!(initial_opts.capacity, 77);
        assert_eq!(
            initial_opts.inspection.max_thumbnail_source_bytes,
            48 * 1024 * 1024
        );
        assert_eq!(
            initial_opts.inspection.external_thumbnail_timeout,
            Duration::from_secs(23)
        );
        assert!(initial_opts.inspection.external_thumbnailers.is_none());
        assert_eq!(loads.load(Ordering::SeqCst), 1);

        *props_slot.borrow_mut() = Some((props, prefs, initial_cache));
    });

    let _ = release_first_tx.send(());
    scope
        .runtime_handle()
        .expect("supervisor runtime")
        .block_on(first_done_rx)
        .expect("first thumbnailer load completed");

    root.with(|| {
        let (props, prefs, initial_cache) = props_slot.borrow().clone().expect("props initialized");
        waker.wait_until(Duration::from_secs(5), || {
            initial_cache
                .options()
                .inspection
                .external_thumbnailers
                .is_some()
        });

        let loaded_opts = initial_cache.options();
        assert_eq!(loaded_opts.capacity, 77);
        let runner = loaded_opts
            .inspection
            .external_thumbnailers
            .as_ref()
            .expect(
                "standalone Properties cache must attach loaded external thumbnailers in place",
            );
        if runner.has_match(Some("video/mp4"), &[]) {
            let video_source = InspectionSource {
                path: video_path.clone(),
                kind: Kind::Video,
                mime: Some(Arc::from("video/mp4")),
                mime_ancestors: Vec::new(),
                size: Some(9),
                modified: None,
            };
            assert!(initial_cache.supports_thumbnail(&video_source));
        }

        // Preview edits reconfigure the same Cache instance in place, preserving thumbnailers.
        prefs
            .edit(|p| p.files.preview.cache_entries = 99)
            .expect("update preview cache entries");
        flush();
        let resized_opts = initial_cache.options();
        assert_eq!(resized_opts.capacity, 99);
        assert!(resized_opts.inspection.external_thumbnailers.is_some());
        assert!(props.0.cache_revision.get_untracked() >= 1);

        // Disabling thumbnailers detaches the external runner from the same cache instance.
        prefs
            .edit(|p| p.thumbnailers.enabled = false)
            .expect("disable external thumbnailers");
        flush();
        assert!(
            initial_cache
                .options()
                .inspection
                .external_thumbnailers
                .is_none()
        );

        // Re-enabling starts a new async load; unmounting cancels it cleanly.
        prefs
            .edit(|p| p.thumbnailers.enabled = true)
            .expect("re-enable external thumbnailers");
        flush();
        assert_eq!(loads.load(Ordering::SeqCst), 2);
    });

    scope
        .runtime_handle()
        .expect("supervisor runtime")
        .block_on(second_started_rx)
        .expect("second load started");

    drop(props_slot);
    root.unmount();

    scope
        .runtime_handle()
        .expect("supervisor runtime")
        .block_on(second_dropped_rx)
        .expect("unmounting standalone Properties cancels in-flight thumbnailer load");
    assert_eq!(second_dropped.load(Ordering::SeqCst), 1);
    supervisor.shutdown();
}

#[test]
fn properties_child_owner_disposes_selection_signals_without_disposing_parent() {
    let _ = install();
    set_frame_waker(Arc::new(TestWaker::default()));
    let supervisor = Supervisor::new(false).expect("start test supervisor");
    let scope = supervisor.scope();
    let temp = tempfile::tempdir().expect("tempdir");
    let file_path = temp.path().join("item.txt");
    std::fs::write(&file_path, b"hello").expect("write item");

    let parent_owner = Owner::new();
    parent_owner.with(|| {
        crate::entities::file::directory::MimeCatalog::install_fixture(Gds::install(scope.clone()))
    });
    let parent_signal = parent_owner.with(|| RwSignal::new_local(42u32));
    let shared_cache = parent_owner.with(|| Cache::with_scope(scope.clone(), Options::default()));

    let child_owner = parent_owner.child();
    let props = Properties::new_with_cache(
        child_owner,
        file_path,
        shared_cache.clone(),
        scope,
        false,
        false,
    );
    let entry_signal = props.0.entry;
    assert!(entry_signal.try_get_untracked().is_some());

    drop(props);

    assert!(
        entry_signal.try_get_untracked().is_none(),
        "dropping Properties must dispose its child Owner arena slots"
    );
    assert_eq!(
        parent_signal.try_get_untracked(),
        Some(42),
        "disposing a Properties child Owner must not dispose parent window signals"
    );
    // Shared cache must remain usable (not retired) when owns_cache is false.
    shared_cache.reconfigure(Options::default());

    parent_owner.cleanup();
    supervisor.shutdown();
}

#[test]
fn properties_reload_survives_transient_hole_owner_cleanup() {
    let _ = install();
    let waker = Arc::new(NotifyWaker::default());
    set_frame_waker(Arc::clone(&waker) as Arc<dyn FrameWaker>);
    let supervisor = Supervisor::new(false).expect("start test supervisor");
    let scope = supervisor.scope();
    let temp = tempfile::tempdir().expect("tempdir");
    let file_path = temp.path().join("stable-owner.txt");
    std::fs::write(&file_path, b"hello").expect("write item");

    let parent_owner = Owner::new();
    parent_owner.with(|| {
        crate::entities::file::directory::MimeCatalog::install_fixture(Gds::install(scope.clone()))
    });
    let shared_cache = parent_owner.with(|| Cache::with_scope(scope.clone(), Options::default()));

    // Construct cached `Properties` while a transient `{move || ...}` hole Owner is current,
    // then immediately dispose the transient hole Owner. Its reload task must stay attached to
    // `props`'s own child Owner (parented to `parent_owner`) and still reach `EntryState::Ready`.
    let transient_hole_owner = parent_owner.child();
    let props = transient_hole_owner.with(|| {
        let child_owner = parent_owner.child();
        Properties::new_with_cache(
            child_owner,
            file_path.clone(),
            shared_cache,
            scope,
            false,
            false,
        )
    });
    transient_hole_owner.cleanup();

    waker.wait_until(Duration::from_secs(5), || {
        matches!(
            props.0.entry.try_get_untracked(),
            Some(super::EntryState::Ready(_))
        )
    });

    drop(props);
    parent_owner.cleanup();
    supervisor.shutdown();
}

#[test]
fn measure_local_directories_reports_exact_for_readable_tree() {
    let temp = tempfile::tempdir().expect("tempdir");
    let sub = temp.path().join("sub");
    std::fs::create_dir_all(&sub).expect("create subdir");
    std::fs::write(temp.path().join("a.bin"), vec![0u8; 100]).expect("write a");
    std::fs::write(sub.join("b.bin"), vec![0u8; 250]).expect("write b");

    let cancel = AtomicBool::new(false);
    let result = measure_local_directories(&[temp.path().to_path_buf()], &cancel);
    assert_eq!(result, Some(DirectoryMeasurement::Exact(350)));
}

#[test]
fn measure_local_directories_reports_unavailable_for_missing_dir() {
    let temp = tempfile::tempdir().expect("tempdir");
    let missing = temp.path().join("does-not-exist");

    let cancel = AtomicBool::new(false);
    let result = measure_local_directories(&[missing], &cancel);
    assert_eq!(result, Some(DirectoryMeasurement::Unavailable));
}

#[cfg(unix)]
#[test]
fn measure_local_directories_marks_unreadable_subdir_as_partial() {
    use std::os::unix::fs::PermissionsExt as _;

    if rustix::process::getuid().is_root() {
        return;
    }

    let temp = tempfile::tempdir().expect("tempdir");
    let readable = temp.path().join("readable.bin");
    let locked = temp.path().join("locked");
    std::fs::write(&readable, vec![0u8; 128]).expect("write readable");
    std::fs::create_dir(&locked).expect("create locked dir");
    std::fs::write(locked.join("secret.bin"), vec![0u8; 512]).expect("write secret");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))
        .expect("remove dir permissions");

    let cancel = AtomicBool::new(false);
    let result = measure_local_directories(&[temp.path().to_path_buf()], &cancel);

    // Restore permissions before assertions so tempdir cleanup always succeeds.
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700))
        .expect("restore dir permissions");

    assert_eq!(
        result,
        Some(DirectoryMeasurement::Partial {
            bytes: 128,
            capped: false,
            skipped_errors: 1,
        }),
        "skipped walkdir error must never report an exact folder size"
    );
}

#[test]
fn format_multi_dir_size_distinguishes_exact_partial_and_unavailable() {
    let exact = format_multi_dir_size(
        MultiDirSizeState::Measured(DirectoryMeasurement::Exact(100)),
        50,
        false,
    );
    assert_eq!(exact, EntryPresentation::format_size(150));

    let partial = format_multi_dir_size(
        MultiDirSizeState::Measured(DirectoryMeasurement::Partial {
            bytes: 100,
            capped: false,
            skipped_errors: 1,
        }),
        50,
        false,
    );
    assert_eq!(
        partial,
        format!("≥ {}", EntryPresentation::format_size(150))
    );

    let unavailable_only = format_multi_dir_size(
        MultiDirSizeState::Measured(DirectoryMeasurement::Unavailable),
        0,
        false,
    );
    assert_eq!(unavailable_only, UNKNOWN_VALUE);

    let unavailable_with_files = format_multi_dir_size(
        MultiDirSizeState::Measured(DirectoryMeasurement::Unavailable),
        50,
        false,
    );
    assert_eq!(
        unavailable_with_files,
        format!("≥ {}", EntryPresentation::format_size(50))
    );
}

#[test]
fn summarize_details_selection_resolves_single_and_50k_range_without_row_key_calls() {
    use std::path::PathBuf;

    use super::{DetailsSelection, summarize_details_selection};
    use crate::{
        entities::{
            file::directory::{Entry, EntryDetails, EntryKind},
            location::{Location, places::Places},
        },
        pages::workspace::state::model::{Row, Tab, take_row_key_calls},
        shared::lib::selection::SelectionBacking,
    };

    const COUNT: usize = 50_000;
    let dir = PathBuf::from("/tmp/files-details-50k");
    let places = Places::default();
    let mut tab = Tab::new(1, Location::from(dir.as_path()), &places, false);
    tab.rows = (0..COUNT)
        .map(|index| {
            let name = format!("doc-{index:05}.bin");
            Row::File(Entry::new(
                dir.join(&name),
                name.into(),
                EntryKind::File,
                Some(index as u64),
                None,
                EntryDetails::default(),
            ))
        })
        .collect();
    tab.backing = SelectionBacking::from_items(tab.rows.iter().map(Row::key));

    let _ = take_row_key_calls();

    // Single-item details resolves in O(1) with zero Row::key calls.
    let target = tab.backing.items()[41_234].clone();
    tab.navigation.view_mut().selection.set_single(target);
    match summarize_details_selection(&tab) {
        DetailsSelection::Single(row) => {
            assert_eq!(row.path(), Some(dir.join("doc-41234.bin").as_path()));
        }
        _ => panic!("expected single-item details selection"),
    }
    assert_eq!(
        take_row_key_calls(),
        0,
        "single-item details lookup must not scan rows or call Row::key"
    );

    // 50,000-row range summarizes counts and sizes with zero Row::key calls.
    let backing = Arc::clone(&tab.backing);
    tab.navigation
        .view_mut()
        .selection
        .set_range(&backing, 0, COUNT - 1);
    let _ = take_row_key_calls();
    match summarize_details_selection(&tab) {
        DetailsSelection::Multiple(summary) => {
            assert_eq!(summary.count, COUNT);
            assert_eq!(summary.files, COUNT);
            assert_eq!(summary.folders, 0);
            assert_eq!(summary.links, 0);
            assert_eq!(
                summary.file_bytes,
                (COUNT as u64) * ((COUNT as u64) - 1) / 2
            );
            assert!(!summary.has_unsized_non_local);
        }
        _ => panic!("expected multi-item details summary"),
    }
    assert_eq!(take_row_key_calls(), 0);
}

#[test]
fn properties_window_registry_reuses_pending_windows_and_removes_closed_paths() {
    use super::PropertiesWindows;
    use crate::pages::workspace::shell::chrome::tests::run_browser_harness;
    let temp = tempfile::tempdir().unwrap();
    let a = temp.path().join("A");
    let b = temp.path().join("B");
    std::fs::create_dir(&a).unwrap();
    std::fs::create_dir(&b).unwrap();
    run_browser_harness(
        temp.path(),
        (800.0, 640.0),
        Default::default(),
        |_| AnyView::new(()),
        |harness, browser| {
            let registry = PropertiesWindows::default();
            let open = |paths, token| {
                browser
                    .services()
                    .owner
                    .with(|| registry.open(paths, token))
            };
            let handle = |path: &std::path::Path| {
                registry
                    .0
                    .borrow()
                    .get(path)
                    .unwrap()
                    .upgrade()
                    .unwrap()
                    .handle
                    .get()
                    .unwrap()
                    .clone()
            };
            open(vec![a.clone(), b.clone(), a.clone()], "");
            let first = handle(&a);
            open(vec![a.clone()], "second-request");
            assert_eq!(first.id(), handle(&a).id());
            harness.settle(12);
            let other = handle(&b);
            assert!(first.is_open() && other.is_open());
            assert_eq!(harness.platform().offscreens().len(), 3);

            first.close();
            harness.settle(12);
            assert!(!registry.0.borrow().contains_key(&a));
            assert!(other.is_open());
            open(vec![a.clone()], "");
            harness.settle(12);
            assert_ne!(handle(&a).id(), first.id());
            assert_eq!(handle(&b).id(), other.id());
        },
    );
}
