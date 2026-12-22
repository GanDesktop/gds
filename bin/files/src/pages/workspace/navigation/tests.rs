use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use gds::service::{
    remote::{Address, Entry as RemoteEntry, EntryKind as RemoteKind},
    task_manager::Scope as TaskScope,
};

use super::{
    enrichment::{
        EnrichmentBatchApply, EnrichmentBatchOutcome, EnrichmentDoneOutcome,
        apply_enrichment_aborted, apply_enrichment_batch, apply_enrichment_done,
        reset_enrich_queue_admissions, take_enrich_queue_admissions,
    },
    loader::{DirLoadMsg, apply_aborted_load, coalesce_dir_load_msg},
    remote::{RemotePromptCancelAction, apply_remote_prompt_cancelled},
    tabs::toggle_tab_or_selected_favorite,
    watchers::{
        DirectoryWatchOutcome, apply_directory_watch_reconcile, should_refresh_collection_watch,
    },
};
use crate::entities::{
    file::{
        columns::Column,
        directory::{
            DirectorySnapshot, EnrichmentNeed, Entry, EntryDetails, EntryKind, ReadOptions,
        },
        sorting::{Direction, Key, Sort},
    },
    location::{Location, navigation::LoadPhase, places::Places, scheme::TagAddress},
};
use crate::pages::workspace::{
    projection::{
        capabilities::{LocationCapabilities, sortable_columns_for_contents},
        rows::{pinned_tab_locations, sync_pinned_navigation},
        virtual_entry::{AsVirtualEntry, matches_virtual_filter, sort_virtual_entries},
    },
    state::{
        enrichment::{EnrichQueue, Enrichment, next_worker_id},
        model::{Contents, Row, State, Tab, TabStrip},
    },
};

fn remote_item(name: &str, kind: RemoteKind, size: Option<u64>, secs: u64) -> RemoteEntry {
    let base = Address::parse("sftp://user@example.com/root").expect("valid remote test address");
    let address = base.child(name).expect("valid remote child");
    RemoteEntry {
        address,
        name: name.to_owned(),
        kind,
        size,
        modified: Some(UNIX_EPOCH + Duration::from_secs(secs)),
    }
}

fn make_state(tabs: Vec<Tab>, active: usize, places: Places) -> State {
    let next_tab = (tabs.len() as u64) + 1;
    State::new(
        TabStrip::new(tabs, active),
        next_tab,
        PathBuf::from("/home/tester"),
        places,
        None,
    )
}

#[test]
fn remote_sort_keeps_directories_first_and_ties_stable() {
    let mut entries = vec![
        remote_item("zeta.txt", RemoteKind::File, Some(5), 10),
        remote_item("docs", RemoteKind::Directory, None, 5),
        remote_item("alpha.txt", RemoteKind::File, Some(5), 20),
    ];
    sort_virtual_entries(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        &mut entries,
        Sort {
            key: Key::Size,
            direction: Direction::Ascending,
        },
        AsVirtualEntry::as_virtual_entry,
    );
    assert_eq!(entries[0].name, "docs");
    assert_eq!(entries[1].name, "alpha.txt");
    assert_eq!(entries[2].name, "zeta.txt");
}

#[test]
fn remote_sort_descending_keeps_directories_first_and_reverses_files() {
    let mut entries = vec![
        remote_item("small.txt", RemoteKind::File, Some(5), 10),
        remote_item("dir-b", RemoteKind::Directory, None, 5),
        remote_item("large.txt", RemoteKind::File, Some(50), 20),
        remote_item("dir-a", RemoteKind::Directory, None, 15),
    ];
    sort_virtual_entries(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        &mut entries,
        Sort {
            key: Key::Size,
            direction: Direction::Descending,
        },
        AsVirtualEntry::as_virtual_entry,
    );
    assert_eq!(entries[0].name, "dir-b");
    assert_eq!(entries[1].name, "dir-a");
    assert_eq!(entries[2].name, "large.txt");
    assert_eq!(entries[3].name, "small.txt");
}

#[test]
fn remote_sort_by_type_orders_directories_files_by_category_then_links() {
    let mut entries = vec![
        remote_item("shortcut", RemoteKind::SymbolicLink, None, 10),
        remote_item("photo.png", RemoteKind::File, Some(100), 10),
        remote_item("readme.txt", RemoteKind::File, Some(20), 10),
        remote_item("assets", RemoteKind::Directory, None, 10),
    ];
    sort_virtual_entries(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        &mut entries,
        Sort {
            key: Key::Type,
            direction: Direction::Ascending,
        },
        AsVirtualEntry::as_virtual_entry,
    );
    assert_eq!(entries[0].name, "assets");
    assert_eq!(entries[1].name, "readme.txt");
    assert_eq!(entries[2].name, "photo.png");
    assert_eq!(entries[3].name, "shortcut");
}

#[test]
fn filter_remote_entries_respects_hidden_toggle_and_substring_query() {
    let entries = [
        remote_item(".env", RemoteKind::File, Some(12), 1),
        remote_item("Report.PDF", RemoteKind::File, Some(40), 2),
        remote_item("notes.txt", RemoteKind::File, Some(10), 3),
    ];
    let visible_only: Vec<_> = entries
        .iter()
        .filter(|entry| matches_virtual_filter(entry.as_virtual_entry(), "", false))
        .collect();
    assert_eq!(visible_only.len(), 2);
    assert_eq!(visible_only[0].name, "Report.PDF");

    let with_hidden: Vec<_> = entries
        .iter()
        .filter(|entry| matches_virtual_filter(entry.as_virtual_entry(), "env", true))
        .collect();
    assert_eq!(with_hidden.len(), 1);
    assert_eq!(with_hidden[0].name, ".env");

    let case_insensitive: Vec<_> = entries
        .iter()
        .filter(|entry| matches_virtual_filter(entry.as_virtual_entry(), "report", false))
        .collect();
    assert_eq!(case_insensitive.len(), 1);
    assert_eq!(case_insensitive[0].name, "Report.PDF");
}

#[test]
fn toggle_pin_repartitions_tabs_and_preserves_active_tab_identity() {
    let places = Places::default();
    let loc_a = Location::from(PathBuf::from("/tmp/a").as_path());
    let loc_b = Location::from(PathBuf::from("/tmp/b").as_path());
    let loc_c = Location::from(PathBuf::from("/tmp/c").as_path());
    let mut strip = TabStrip::new(
        vec![
            Tab::new(1, loc_a.clone(), &places, true),
            Tab::new(2, loc_b, &places, false),
            Tab::new(3, loc_c.clone(), &places, false),
        ],
        1,
    );

    let pinned_outcome = strip.toggle_pin(2);
    assert_eq!(pinned_outcome, Some((loc_c.clone(), true)));
    assert_eq!(pinned_tab_locations(&strip), vec![loc_a.clone(), loc_c]);
    assert_eq!(strip.active().id, 2);

    let unpinned_outcome = strip.toggle_pin(0);
    assert_eq!(unpinned_outcome, Some((loc_a, false)));
    assert_eq!(strip[0].id, 3);
    assert_eq!(strip[1].id, 1);
    assert_eq!(strip.active().id, 2);
}

#[test]
fn reorder_tab_clamps_within_pinned_and_unpinned_partitions() {
    let places = Places::default();
    let loc_a = Location::from(PathBuf::from("/tmp/a").as_path());
    let loc_b = Location::from(PathBuf::from("/tmp/b").as_path());
    let loc_c = Location::from(PathBuf::from("/tmp/c").as_path());
    let loc_d = Location::from(PathBuf::from("/tmp/d").as_path());
    let mut strip = TabStrip::new(
        vec![
            Tab::new(1, loc_a, &places, true),
            Tab::new(2, loc_b, &places, true),
            Tab::new(3, loc_c, &places, false),
            Tab::new(4, loc_d, &places, false),
        ],
        0,
    );

    let moved_pinned = strip.reorder(0, 3);
    assert_eq!(moved_pinned, Some(true));
    assert_eq!(strip[0].id, 2);
    assert_eq!(strip[1].id, 1);
    assert_eq!(strip.active_index(), 1);

    let moved_unpinned = strip.reorder(3, 0);
    assert_eq!(moved_unpinned, Some(false));
    assert_eq!(strip[2].id, 4);
    assert_eq!(strip[3].id, 3);
}

#[test]
fn sync_pinned_navigation_updates_places_pin_set_and_order() {
    let loc_old = Location::from(PathBuf::from("/tmp/old").as_path());
    let loc_keep = Location::from(PathBuf::from("/tmp/keep").as_path());
    let loc_new = Location::from(PathBuf::from("/tmp/new").as_path());
    let mut places = Places::default();
    places.set_pinned(&loc_old, true);
    places.set_pinned(&loc_keep, true);
    places.reorder_pinned(vec![loc_old.clone(), loc_keep.clone()]);

    let tabs = vec![
        Tab::new(1, loc_new.clone(), &places, true),
        Tab::new(2, loc_keep.clone(), &places, true),
    ];
    let mut state = make_state(tabs, 0, places);

    let changed = sync_pinned_navigation(&mut state, &loc_old, &loc_new);
    assert!(changed);
    assert_eq!(state.places.pinned, vec![loc_new, loc_keep]);
}

#[test]
fn favorite_on_favorites_page_toggles_selected_row_and_ignores_empty_selection() {
    let target = Location::from(PathBuf::from("/tmp/bookmarked").as_path());
    let mut places = Places::default();
    places.set_favorite(target.clone(), true);

    let mut fav_tab = Tab::new(1, Location::Favorites, &places, false);
    let row = Row::Place(target.clone());
    let key = row.key();
    fav_tab.rows = vec![row];

    let mut state = make_state(vec![fav_tab], 0, places);

    // Pressing Ctrl+D with no selected row on Favorites must not bookmark location://favorites.
    let (mutated_empty, cleared_empty) = toggle_tab_or_selected_favorite(&mut state);
    assert!(!mutated_empty);
    assert!(!cleared_empty);
    assert!(!state.places.is_favorite(&Location::Favorites));
    assert!(state.places.is_favorite(&target));

    // Selecting the bookmarked row and toggling removes the target and clears selection.
    state
        .tab_mut()
        .navigation
        .view_mut()
        .selection
        .replace([key]);
    let (mutated_sel, cleared_sel) = toggle_tab_or_selected_favorite(&mut state);
    assert!(mutated_sel);
    assert!(cleared_sel);
    assert!(!state.places.is_favorite(&target));
    assert!(state.tab().navigation.view().selection.is_empty());
}

#[test]
fn trash_and_places_columns_are_unsortable_while_directories_expose_all_columns() {
    let places = Places::default();
    let mut trash_tab = Tab::new(1, Location::Trash, &places, false);
    trash_tab.contents = Contents::Trash(Vec::new());
    let trash_state = make_state(vec![trash_tab], 0, places);
    assert!(sortable_columns_for_contents(&trash_state.tab().contents).is_empty());

    let recent_places = Places::default();
    let mut recent_tab = Tab::new(1, Location::Recent, &recent_places, false);
    recent_tab.contents = Contents::Recent(Vec::new());
    let recent_state = make_state(vec![recent_tab], 0, recent_places);
    assert!(sortable_columns_for_contents(&recent_state.tab().contents).is_empty());

    let fav_places = Places::default();
    let mut fav_tab = Tab::new(1, Location::Favorites, &fav_places, false);
    fav_tab.contents = Contents::Places(Vec::new());
    let fav_state = make_state(vec![fav_tab], 0, fav_places);
    assert!(sortable_columns_for_contents(&fav_state.tab().contents).is_empty());

    let dir_places = Places::default();
    let dir_tab = Tab::new(
        1,
        Location::from(PathBuf::from("/tmp").as_path()),
        &dir_places,
        false,
    );
    let dir_state = make_state(vec![dir_tab], 0, dir_places);
    assert_eq!(
        sortable_columns_for_contents(&dir_state.tab().contents),
        Column::ALL.to_vec()
    );
}

#[test]
fn grid_mode_is_supported_on_places_tags_and_remote_but_disabled_on_trash_volumes_network() {
    let remote_addr = Address::parse("sftp://user@example.com/srv").expect("valid remote address");
    let tag_addr = TagAddress::new("work").expect("valid tag address");
    assert!(LocationCapabilities::for_location(&Location::Recent).supports_grid);
    assert!(LocationCapabilities::for_location(&Location::Favorites).supports_grid);
    assert!(LocationCapabilities::for_location(&Location::Tags(tag_addr)).supports_grid);
    assert!(LocationCapabilities::for_location(&Location::Remote(remote_addr)).supports_grid);
    assert!(!LocationCapabilities::for_location(&Location::Trash).supports_grid);
    assert!(!LocationCapabilities::for_location(&Location::Volumes).supports_grid);
    assert!(!LocationCapabilities::for_location(&Location::Network).supports_grid);
}

#[test]
fn stale_remote_prompt_cancel_ignores_superseded_navigation_and_preserves_active_work() {
    let places = Places::default();
    let local_dir = PathBuf::from("/tmp/local-folder");
    let local_loc = Location::from(local_dir.as_path());
    let remote_a = Location::Remote(
        Address::parse("sftp://user@example.com/a").expect("valid remote address A"),
    );
    let remote_b = Location::Remote(
        Address::parse("sftp://user@example.com/b").expect("valid remote address B"),
    );

    let mut tab = Tab::new(1, local_loc.clone(), &places, false);
    tab.rows = vec![Row::File(Entry::new(
        local_dir.join("notes.txt"),
        "notes.txt".into(),
        EntryKind::File,
        Some(12),
        None,
        EntryDetails::default(),
    ))];

    // 1. Start remote prompt for A, then supersede with a new load for B.
    let req_a = tab
        .navigation
        .prepare_open(remote_a, None, ReadOptions::default());
    tab.set_awaiting_connect(req_a.id());
    let req_b = tab
        .navigation
        .prepare_open(remote_b.clone(), None, ReadOptions::default());
    let work_b = TaskScope::default().named_child("Load remote B");
    let token_b = work_b.token();
    tab.set_load_work(req_b.id(), work_b);

    // Delayed cancellation from A's prompt MUST be ignored and leave B's load intact.
    assert_eq!(
        apply_remote_prompt_cancelled(&mut tab, &req_a),
        RemotePromptCancelAction::Stale
    );
    assert!(tab.navigation.is_current_request(&req_b));
    assert_eq!(
        tab.navigation.load_phase(),
        LoadPhase::PendingInitial(remote_b)
    );
    assert!(tab.has_active_load());
    assert!(!token_b.is_cancelled());
    assert!(matches!(tab.contents, Contents::Directory));
    assert_eq!(tab.rows.len(), 1);

    // 2. Cancelling the current remote request on a tab with prior committed local content
    // returns Cancelled (not FallbackNetwork) and leaves committed contents/rows intact.
    assert_eq!(
        apply_remote_prompt_cancelled(&mut tab, &req_b),
        RemotePromptCancelAction::Cancelled
    );
    assert_eq!(tab.navigation.load_phase(), LoadPhase::Idle);
    assert!(!tab.has_active_load());
    assert!(token_b.is_cancelled());
    assert_eq!(tab.navigation.location(), &local_loc);
    assert!(matches!(tab.contents, Contents::Directory));
    assert_eq!(tab.rows.len(), 1);

    // 3. Cancelling a brand-new unauthenticated remote tab (`Contents::EmptyRemote`)
    // triggers explicit fallback to Location::Network.
    let fresh_remote = Location::Remote(
        Address::parse("sftp://user@example.com/fresh").expect("valid fresh remote"),
    );
    let mut remote_tab = Tab::new(2, fresh_remote, &places, false);
    assert!(matches!(remote_tab.contents, Contents::EmptyRemote));
    let req_fresh = remote_tab
        .navigation
        .prepare_initial(None, ReadOptions::default(), true);
    remote_tab.set_awaiting_connect(req_fresh.id());
    assert_eq!(
        apply_remote_prompt_cancelled(&mut remote_tab, &req_fresh),
        RemotePromptCancelAction::FallbackNetwork
    );
    assert_eq!(remote_tab.navigation.load_phase(), LoadPhase::Idle);
    assert!(!remote_tab.has_active_load());
}

#[test]
fn retired_watchers_never_trigger_refresh_on_replacement_route() {
    let places = Places::default();
    let dir_a = PathBuf::from("/tmp/watch-a");
    let mut tab = Tab::new(1, Location::from(dir_a.as_path()), &places, false);
    let scope = TaskScope::default();

    let watch_1 = scope.named_child("Watch A");
    let token_1 = watch_1.token();
    let gen_1 = tab.set_watch(watch_1);

    let watch_2 = scope.named_child("Watch B");
    let token_2 = watch_2.token();
    let gen_2 = tab.set_watch(watch_2);

    assert!(token_1.is_cancelled());
    assert!(!token_2.is_cancelled());
    assert!(!tab.is_watch_current(gen_1));
    assert!(tab.is_watch_current(gen_2));

    let rev = tab.navigation.revision();
    // A closed-scope error (`Err(())`) from retired watcher gen_1 MUST be ignored instead of
    // refreshing the replacement route.
    assert_eq!(
        apply_directory_watch_reconcile(&mut tab, gen_1, rev, Err(())),
        DirectoryWatchOutcome::IgnoreStale
    );
    // The active watcher gen_2 still escalates real reconciliation errors to RefreshTab.
    assert_eq!(
        apply_directory_watch_reconcile(&mut tab, gen_2, rev, Err(())),
        DirectoryWatchOutcome::RefreshTab
    );

    // Collection watchers (Recent / Trash) likewise reject retired generations even if the
    // tab navigates back to the same collection location.
    let mut recent_tab = Tab::new(2, Location::Recent, &places, false);
    let r1 = recent_tab.set_watch(scope.named_child("Recent watch 1"));
    let r2 = recent_tab.set_watch(scope.named_child("Recent watch 2"));
    assert!(!should_refresh_collection_watch(
        &recent_tab,
        r1,
        &Location::Recent
    ));
    assert!(should_refresh_collection_watch(
        &recent_tab,
        r2,
        &Location::Recent
    ));
    recent_tab.clear_watch();
    assert!(!should_refresh_collection_watch(
        &recent_tab,
        r2,
        &Location::Recent
    ));
}

#[test]
fn superseded_enrichment_worker_for_same_revision_does_not_clobber_replacement() {
    use std::sync::{Arc, Mutex};

    let root = tempfile::tempdir().expect("tempdir");
    let file_path = root.path().join("alpha.txt");
    std::fs::write(&file_path, "hello").expect("write alpha.txt");

    let places = Places::default();
    let loc = Location::from(root.path());
    let mut tab = Tab::new(1, loc, &places, false);
    let req = tab.navigation.prepare_initial(
        Some(root.path().to_path_buf()),
        ReadOptions::default(),
        true,
    );
    let snapshot = Arc::new(DirectorySnapshot {
        mime_generation: crate::entities::file::directory::MimeGeneration::fixture_empty(),
        path: root.path().to_path_buf(),
        entries: Arc::from([Entry::new(
            file_path,
            "alpha.txt".into(),
            EntryKind::File,
            Some(5),
            None,
            EntryDetails::default(),
        )]),
        warnings: Vec::new(),
        options: ReadOptions::default(),
    });
    tab.navigation
        .finish_load(&req, Ok(Some(snapshot)))
        .expect("commit directory snapshot");
    let revision = tab.navigation.revision();

    let scope = TaskScope::default();
    let narrow_need = EnrichmentNeed {
        children: true,
        ..EnrichmentNeed::default()
    };
    let wide_need = EnrichmentNeed {
        children: true,
        content: true,
        symlinks: true,
        ..EnrichmentNeed::default()
    };

    let worker_1 = next_worker_id();
    let owner_1 = scope.named_child("Enrich worker 1");
    let token_1 = owner_1.token();
    tab.enrichment = Some(Enrichment::Running {
        worker_id: worker_1,
        revision,
        need: narrow_need,
        completed: None,
        _work: owner_1,
        queue: Arc::new(Mutex::new(EnrichQueue::default())),
    });

    // Replace worker 1 with worker 2 on the SAME directory revision.
    let worker_2 = next_worker_id();
    let owner_2 = scope.named_child("Enrich worker 2");
    let token_2 = owner_2.token();
    tab.enrichment = Some(Enrichment::Running {
        worker_id: worker_2,
        revision,
        need: wide_need,
        completed: None,
        _work: owner_2,
        queue: Arc::new(Mutex::new(EnrichQueue::default())),
    });
    assert!(token_1.is_cancelled());
    assert!(!token_2.is_cancelled());

    // Buffered Batch and Done from worker 1 for the SAME revision MUST be rejected and MUST NOT
    // overwrite worker 2 or cancel worker 2's TaskOwner.
    assert_eq!(
        apply_enrichment_batch(
            &mut tab,
            EnrichmentBatchApply {
                worker_id: worker_1,
                revision,
                updates: &[],
                reorder_relevant: true,
                picker: None,
                viewport_range: 0..10,
                is_active: true,
            },
        ),
        EnrichmentBatchOutcome::Stale
    );
    assert_eq!(
        apply_enrichment_done(&mut tab, worker_1, revision, narrow_need),
        EnrichmentDoneOutcome::Stale
    );
    assert!(!token_2.is_cancelled());
    assert!(
        tab.enrichment
            .as_ref()
            .is_some_and(|active| active.is_running_worker(revision, worker_2))
    );

    // Worker 2's own Done transitions enrichment to Complete cleanly.
    assert_eq!(
        apply_enrichment_done(&mut tab, worker_2, revision, wide_need),
        EnrichmentDoneOutcome::Completed
    );
    assert!(matches!(
        tab.enrichment,
        Some(Enrichment::Complete {
            revision: done_rev,
            need: done_need,
        }) if done_rev == revision && done_need == wide_need
    ));
}

#[test]
fn coalesce_dir_load_msg_keeps_newest_partial_and_preserves_queued_done() {
    use std::sync::Arc;
    use tokio::sync::mpsc;

    let make_snap = |count: usize| {
        let entries: Vec<Entry> = (0..count)
            .map(|idx| {
                let name = format!("entry-{idx:02}.txt");
                Entry::new(
                    PathBuf::from(format!("/tmp/coalesce/{name}")),
                    name.into(),
                    EntryKind::File,
                    Some(1),
                    None,
                    EntryDetails::default(),
                )
            })
            .collect();
        Arc::new(DirectorySnapshot {
            mime_generation: crate::entities::file::directory::MimeGeneration::fixture_empty(),
            path: PathBuf::from("/tmp/coalesce"),
            entries: entries.into(),
            warnings: Vec::new(),
            options: ReadOptions::default(),
        })
    };

    // Multiple queued partials collapse to only the newest cumulative snapshot.
    let (tx, mut rx) = mpsc::unbounded_channel();
    tx.send(DirLoadMsg::Partial(make_snap(10))).unwrap();
    tx.send(DirLoadMsg::Partial(make_snap(25))).unwrap();
    tx.send(DirLoadMsg::Partial(make_snap(35))).unwrap();
    let first = rx.try_recv().unwrap();
    match coalesce_dir_load_msg(first, &mut rx) {
        DirLoadMsg::Partial(snap) => assert_eq!(snap.entries.len(), 35),
        DirLoadMsg::Done(_) => panic!("expected newest Partial"),
    }
    assert!(rx.try_recv().is_err());

    // If Done is already queued behind partials, promote Done directly without dropping it.
    let (tx, mut rx) = mpsc::unbounded_channel();
    tx.send(DirLoadMsg::Partial(make_snap(10))).unwrap();
    tx.send(DirLoadMsg::Partial(make_snap(25))).unwrap();
    tx.send(DirLoadMsg::Done(Ok(Some(make_snap(40))))).unwrap();
    let first = rx.try_recv().unwrap();
    match coalesce_dir_load_msg(first, &mut rx) {
        DirLoadMsg::Done(Ok(Some(snap))) => assert_eq!(snap.entries.len(), 40),
        _ => panic!("expected queued Done(40) to be preserved"),
    }
    assert!(rx.try_recv().is_err());
}

#[test]
fn streaming_partial_rows_stay_visible_and_cancel_preserves_committed_contents() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use gds::app::Gds;
    use gds::i18n::Language;
    use gds::service::task_manager::Supervisor;
    use tokio_util::sync::CancellationToken;
    use zgui::{
        app::Fonts,
        geom::{DevicePx, Size},
        platform::{AppHandler, PlatformError, Surface, SurfaceEvent},
        runtime::AppError,
    };
    use zgui_platform_headless::Harness;

    use crate::entities::file::directory;
    use crate::entities::location::volumes;
    use crate::entities::preferences;
    use crate::pages::workspace::{
        navigation::Navigator,
        projection::Rows,
        shell::{Browser, view::WorkspaceView, view::tests::wait_for_ui},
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
    let slow_dir = home.join("slow");
    std::fs::create_dir_all(&slow_dir).expect("create slow dir");
    std::fs::write(home.join("stay.txt"), "home").expect("write stay.txt");
    for idx in 0..4 {
        std::fs::write(slow_dir.join(format!("item-{idx:02}.txt")), "x").expect("write slow item");
    }

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let start = home.clone();

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(960.0),
            DevicePx(640.0),
        )));
        let browser = browser_slot.borrow().clone().expect("browser constructed");
        wait_for_ui(&mut harness, "initial directory rows", |_| {
            browser.read_untracked(|state| {
                !state.tab().navigation.is_loading() && state.tab().rows.len() >= 2
            })
        });

        let initial_rows = browser.read_untracked(|state| state.tab().rows.len());
        assert!(initial_rows >= 2);

        // 1. Cancelling a pending Trash load before completion preserves the committed
        // directory contents and rows instead of stranding the view on an indefinite spinner.
        let trash_req = browser.update(|state| {
            state
                .tab_mut()
                .navigation
                .prepare_open(Location::Trash, None, ReadOptions::default())
        });
        wait_for_ui(&mut harness, "pending Trash view", |_| {
            WorkspaceView(&browser).is_body_loading()
        });
        assert!(
            browser.read_untracked(|state| state.tab().navigation.is_current_request(&trash_req))
        );

        Navigator(&browser).cancel_location_load();
        wait_for_ui(&mut harness, "directory view after cancellation", |_| {
            WorkspaceView(&browser).is_body_list()
        });
        assert_eq!(
            browser.read_untracked(|state| {
                let tab = state.tab();
                (
                    tab.navigation.load_phase(),
                    matches!(tab.contents, Contents::Directory),
                    tab.rows.len(),
                )
            }),
            (LoadPhase::Idle, true, initial_rows)
        );

        // 2. PendingInitial shows the loading spinner; once apply_partial_load commits partial
        // rows, WorkspaceView renders the live List with a streaming PageNotice instead of hiding
        // results behind the full-pane spinner.
        let cancel = CancellationToken::new();
        let mut partials = Vec::new();
        let slow_loc = Location::from(slow_dir.as_path());
        let (tab_id, stream_req) = browser.update(|state| {
            let tab = state.tab_mut();
            let req = tab.navigation.prepare_open(
                slow_loc.clone(),
                Some(slow_dir.clone()),
                ReadOptions::default(),
            );
            (tab.id, req)
        });
        let final_snap = stream_req
            .load_base_streaming(
                &crate::entities::file::directory::MimeGeneration::fixture(),
                directory::StreamOptions {
                    initial_delay: Duration::ZERO,
                    interval: Duration::ZERO,
                    min_entries: 2,
                },
                &cancel,
                |snap| partials.push(snap),
            )
            .expect("stream slow dir")
            .expect("local snapshot");
        assert!(!partials.is_empty());

        wait_for_ui(&mut harness, "pending directory view", |_| {
            WorkspaceView(&browser).is_body_loading()
        });

        browser.update(|state| {
            let tab = state.tab_mut();
            let outcome = tab
                .navigation
                .apply_partial_load(&stream_req, Arc::clone(&partials[0]));
            assert_eq!(
                outcome,
                crate::entities::location::navigation::PartialLoadOutcome::FirstCommit
            );
            tab.contents = Contents::Directory;
        });
        Rows(&browser).reproject(tab_id);
        wait_for_ui(&mut harness, "partial list with streaming notice", |_| {
            WorkspaceView(&browser).is_body_list() && WorkspaceView(&browser).has_page_notice()
        });
        assert_eq!(
            browser.read_untracked(|state| state.tab().rows.len()),
            partials[0].entries.len()
        );

        // Finishing the load clears the streaming notice and projects the full snapshot.
        browser.update(|state| {
            let outcome = state
                .tab_mut()
                .navigation
                .finish_load(&stream_req, Ok(Some(final_snap)))
                .expect("finish streamed load");
            assert_eq!(
                outcome,
                crate::entities::location::navigation::LoadOutcome::Applied
            );
        });
        Rows(&browser).reproject(tab_id);
        wait_for_ui(
            &mut harness,
            "completed list without streaming notice",
            |_| {
                WorkspaceView(&browser).is_body_list() && !WorkspaceView(&browser).has_page_notice()
            },
        );
        assert_eq!(browser.read_untracked(|state| state.tab().rows.len()), 4);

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
            let app = crate::entities::file::directory::MimeCatalog::install_fixture(Gds::install(
                scope.clone(),
            ));
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::English).expect("English catalog"));
            let _prefs = preferences::Service::install(preferences::Preferences::default(), &scope)
                .expect("preferences service");
            let browser = Browser::new(
                Default::default(),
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
        .expect("streaming partial + cancel preservation test ran");
}

#[derive(Default)]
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

fn pump_until(
    harness: &mut zgui_platform_headless::Harness<Box<dyn zgui::platform::AppHandler>>,
    timeout: Duration,
    mut ready: impl FnMut() -> bool,
) {
    let deadline = std::time::Instant::now() + timeout;
    'wait: loop {
        harness.pump();
        let outcome = zgui::reactive::flush();
        if ready() {
            break 'wait;
        }
        if outcome.needs_another_frame {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for headless workspace condition"
            );
            continue;
        }
        let surfaces = harness.platform().offscreens();
        while !harness.platform().has_pending_wakes()
            && !surfaces.iter().any(|surface| surface.has_pending_redraw())
        {
            if ready() {
                break 'wait;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for headless workspace condition"
            );
            std::thread::yield_now();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for headless workspace condition"
        );
    }
}

fn run_headless_browser(
    start: PathBuf,
    prefs: crate::entities::preferences::Preferences,
    test_body: impl FnOnce(
        &crate::pages::workspace::shell::Browser,
        &mut zgui_platform_headless::Harness<Box<dyn zgui::platform::AppHandler>>,
    ) + 'static,
) {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use gds::app::Gds;
    use gds::i18n::Language;
    use gds::service::task_manager::Supervisor;
    use zgui::{
        app::Fonts,
        geom::{DevicePx, Size},
        platform::{AppHandler, PlatformError, Surface, SurfaceEvent},
        runtime::AppError,
    };
    use zgui_platform_headless::Harness;

    use crate::entities::location::volumes;
    use crate::entities::preferences;
    use crate::pages::workspace::{shell::Browser, state::LaunchOptions};
    use crate::shared::i18n as files_i18n;

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let bg_scope = supervisor.scope();
    let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
    let slot_for_view = Rc::clone(&browser_slot);
    let test_body = RefCell::new(Some(test_body));

    let driver = move |handler: Box<dyn AppHandler>| -> Result<(), PlatformError> {
        let mut harness = Harness::new(handler);
        harness.deliver_to_first(SurfaceEvent::Resized(Size::new(
            DevicePx(960.0),
            DevicePx(640.0),
        )));
        harness.settle(12);

        let browser = browser_slot.borrow().clone().expect("browser constructed");
        pump_until(&mut harness, Duration::from_secs(5), || {
            browser.read_untracked(|state| {
                !state.tab().navigation.is_loading() && state.tab().navigation.has_directory()
            })
        });
        harness.settle(4);

        if let Some(body) = test_body.borrow_mut().take() {
            body(&browser, &mut harness);
        }
        harness.shut_down();
        Ok(())
    };

    zgui::app()
        .with_fonts(Fonts::shipped_only())
        .with_size(960.0, 640.0)
        .with_renderer(Box::new(|_: &Arc<dyn Surface>, target| {
            let mut sink = HeadlessSink::default();
            zgui::render::Renderer::configure(&mut sink, target);
            Ok::<_, AppError>(Box::new(sink) as Box<dyn zgui::render::Renderer>)
        }))
        .run_on(driver, move || {
            let scope = bg_scope.clone();
            let app = crate::entities::file::directory::MimeCatalog::install_fixture(Gds::install(
                scope.clone(),
            ));
            app.appearance().motion().set_enabled(false);
            let _ = app.appearance().install_window_sheet();
            app.i18n()
                .install_catalog(files_i18n::prepare(Language::English).expect("English catalog"));
            let _prefs =
                preferences::Service::install(prefs.clone(), &scope).expect("preferences service");
            let browser = Browser::new(
                Default::default(),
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
        .expect("headless browser fixture ran");
}

#[test]
fn partial_refresh_of_40_files_preserves_40th_selection_across_batches_of_10_25_and_40() {
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    use crate::entities::file::directory;
    use crate::entities::location::navigation::{LoadOutcome, PartialLoadOutcome};
    use crate::entities::preferences::Preferences;
    use crate::pages::workspace::{
        projection::Rows, shell::view::WorkspaceView, state::model::RowKey,
    };

    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join("forty");
    std::fs::create_dir_all(&dir).expect("create dir");
    for idx in 0..40 {
        std::fs::write(dir.join(format!("entry-{idx:02}.txt")), "x").expect("write entry");
    }
    let dir_for_test = dir.clone();

    run_headless_browser(dir, Preferences::default(), move |browser, harness| {
        assert_eq!(browser.read_untracked(|state| state.tab().rows.len()), 40);

        let key_40 = RowKey::Local(dir_for_test.join("entry-39.txt"));
        let deleted_key = RowKey::Local(dir_for_test.join("deleted.txt"));
        let cancel = CancellationToken::new();
        let full_snap = Arc::new(
            directory::read_directory_base_in(
                &crate::entities::file::directory::MimeGeneration::fixture(),
                &dir_for_test,
                ReadOptions::default(),
                &cancel,
            )
            .expect("read 40-file snapshot"),
        );
        assert_eq!(full_snap.entries.len(), 40);

        let partial_10 = Arc::new(DirectorySnapshot {
            mime_generation: full_snap.mime_generation.clone(),
            path: dir_for_test.clone(),
            entries: full_snap.entries[..10].into(),
            warnings: Vec::new(),
            options: ReadOptions::default(),
        });
        let partial_25 = Arc::new(DirectorySnapshot {
            mime_generation: full_snap.mime_generation.clone(),
            path: dir_for_test.clone(),
            entries: full_snap.entries[..25].into(),
            warnings: Vec::new(),
            options: ReadOptions::default(),
        });

        // Select the 40th file (plus a stale deleted key to verify Done still prunes absent items).
        let (tab_id, refresh_req) = browser.update(|state| {
            let tab = state.tab_mut();
            let view = tab.navigation.view_mut();
            view.selection
                .replace([key_40.clone(), deleted_key.clone()]);
            view.cursor = Some(key_40.clone());
            view.anchor = Some(key_40.clone());
            let req = tab
                .navigation
                .prepare_refresh(Some(dir_for_test.clone()), ReadOptions::default());
            (tab.id, req)
        });

        // Partial batch 10: renders 10 live rows while retaining the 40th file's selection/cursor/anchor.
        browser.update(|state| {
            let tab = state.tab_mut();
            assert_eq!(
                tab.navigation.apply_partial_load(&refresh_req, partial_10),
                PartialLoadOutcome::FirstCommit
            );
            tab.contents = Contents::Directory;
        });
        Rows(browser).reproject(tab_id);
        harness.settle(6);
        assert!(!WorkspaceView(browser).is_body_loading());
        assert!(WorkspaceView(browser).is_body_list());
        assert!(WorkspaceView(browser).has_page_notice());
        browser.read_untracked(|state| {
            let tab = state.tab();
            let view = tab.navigation.view();
            assert!(tab.navigation.is_loading());
            assert_eq!(tab.rows.len(), 10);
            assert!(view.selection.contains(&key_40));
            assert_eq!(view.cursor.as_ref(), Some(&key_40));
            assert_eq!(view.anchor.as_ref(), Some(&key_40));
        });

        // Partial batch 25: renders 25 live rows while STILL retaining the 40th file.
        browser.update(|state| {
            let tab = state.tab_mut();
            assert_eq!(
                tab.navigation.apply_partial_load(&refresh_req, partial_25),
                PartialLoadOutcome::Updated
            );
        });
        Rows(browser).reproject(tab_id);
        harness.settle(6);
        browser.read_untracked(|state| {
            let tab = state.tab();
            let view = tab.navigation.view();
            assert!(tab.navigation.is_loading());
            assert_eq!(tab.rows.len(), 25);
            assert!(view.selection.contains(&key_40));
            assert_eq!(view.cursor.as_ref(), Some(&key_40));
            assert_eq!(view.anchor.as_ref(), Some(&key_40));
        });

        // Final Done batch 40: restores all 40 rows, keeps the 40th file selected, and prunes absent keys.
        browser.update(|state| {
            assert_eq!(
                state
                    .tab_mut()
                    .navigation
                    .finish_load(&refresh_req, Ok(Some(full_snap)))
                    .expect("finish refresh"),
                LoadOutcome::Applied
            );
        });
        Rows(browser).reproject(tab_id);
        harness.settle(6);
        assert!(!WorkspaceView(browser).is_body_loading());
        assert!(WorkspaceView(browser).is_body_list());
        assert!(!WorkspaceView(browser).has_page_notice());
        browser.read_untracked(|state| {
            let tab = state.tab();
            let view = tab.navigation.view();
            assert!(!tab.navigation.is_loading());
            assert_eq!(tab.rows.len(), 40);
            assert!(view.selection.contains(&key_40));
            assert!(!view.selection.contains(&deleted_key));
            assert_eq!(view.cursor.as_ref(), Some(&key_40));
            assert_eq!(view.anchor.as_ref(), Some(&key_40));
        });
    });
}

#[test]
fn filter_edits_reuse_cached_descending_sort_with_zero_extra_sorter_calls() {
    use crate::entities::file::sorting;
    use crate::entities::preferences::Preferences;
    use crate::pages::workspace::{navigation::Navigator, projection::Rows};

    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join("forty-filter");
    std::fs::create_dir_all(&dir).expect("create dir");
    for idx in 0..40 {
        std::fs::write(dir.join(format!("entry-{idx:02}.txt")), "x").expect("write entry");
    }

    sorting::reset_sort_invocation_stats();
    run_headless_browser(dir, Preferences::default(), move |browser, _harness| {
        // Default ascending Name sort reused the snapshot's canonical order with 0 sorter calls.
        assert_eq!(browser.read_untracked(|state| state.tab().rows.len()), 40);
        assert_eq!(sorting::sort_invocation_stats(), (0, 0));

        // Sort descending by Name -> exactly 1 initial sort over all 40 items.
        Rows(browser).apply_tab_sort(|_| Sort {
            key: Key::Name,
            direction: Direction::Descending,
        });
        assert_eq!(sorting::sort_invocation_stats(), (1, 40));
        browser.read_untracked(|state| {
            let rows = &state.tab().rows;
            assert_eq!(rows.len(), 40);
            assert_eq!(rows[0].label(), "entry-39.txt");
            assert_eq!(rows[39].label(), "entry-00.txt");
        });

        // Filtering "entry" -> "entry-2" -> "" must perform ZERO calls to `sort_indices`.
        sorting::reset_sort_invocation_stats();
        let nav = Navigator(browser);
        nav.filter("entry".to_owned());
        assert_eq!(browser.read_untracked(|state| state.tab().rows.len()), 40);
        assert_eq!(sorting::sort_invocation_stats(), (0, 0));

        nav.filter("entry-2".to_owned());
        browser.read_untracked(|state| {
            let rows = &state.tab().rows;
            assert_eq!(rows.len(), 10);
            assert_eq!(rows[0].label(), "entry-29.txt");
            assert_eq!(rows[9].label(), "entry-20.txt");
        });
        assert_eq!(sorting::sort_invocation_stats(), (0, 0));

        nav.filter(String::new());
        browser.read_untracked(|state| {
            let rows = &state.tab().rows;
            assert_eq!(rows.len(), 40);
            assert_eq!(rows[0].label(), "entry-39.txt");
            assert_eq!(rows[39].label(), "entry-00.txt");
        });
        assert_eq!(sorting::sort_invocation_stats(), (0, 0));
    });
}

#[test]
fn seven_hundred_subdirs_enrich_without_sorting_and_scroll_never_respends_offscreen_budget() {
    use zgui::geom::{DevicePx, Point};
    use zgui::view::{ScrollBehavior, ScrollTarget};

    use crate::entities::file::{directory::ChildCount, sorting};
    use crate::entities::preferences::Preferences;
    use crate::pages::workspace::projection::Geometry;

    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join("seven-hundred");
    std::fs::create_dir_all(&dir).expect("create root");
    for idx in 0..700 {
        let sub = dir.join(format!("dir-{idx:04}"));
        std::fs::create_dir(&sub).expect("create subdir");
        if idx == 0 || (420..450).contains(&idx) {
            std::fs::write(sub.join("inside.txt"), "1").expect("write marker child");
        }
    }

    sorting::reset_sort_invocation_stats();
    reset_enrich_queue_admissions();
    run_headless_browser(dir, Preferences::default(), move |browser, harness| {
        pump_until(harness, Duration::from_secs(10), || {
            browser.read_untracked(|state| {
                matches!(state.tab().enrichment, Some(Enrichment::Complete { .. }))
            })
        });

        // Initial load + all child-count enrichment batches under default Name sort: 0 sorter calls!
        assert_eq!(sorting::sort_invocation_stats(), (0, 0));
        let initial_admissions = take_enrich_queue_admissions();
        assert!(!initial_admissions.is_empty());
        let initial_offscreen: usize = initial_admissions.iter().map(|&(_, off)| off).sum();
        assert_eq!(initial_offscreen, 256);

        // Scroll the real list viewport to row 420 and wait for viewport-only enrichment.
        let row_h = Geometry(browser).row_height_untracked().max(1.0);
        let scale = browser.focus().list.scale().max(1.0);
        browser.focus().list.scroll_to(
            ScrollTarget::Offset(Point::new(DevicePx(0.0), DevicePx(420.0 * row_h * scale))),
            ScrollBehavior::Instant,
        );
        pump_until(harness, Duration::from_secs(5), || {
            browser.read_untracked(|state| {
                matches!(state.tab().enrichment, Some(Enrichment::Complete { .. }))
                    && matches!(
                        state.tab().rows.get(420),
                        Some(Row::File(entry)) if entry.details.children == Some(ChildCount { count: 1, truncated: false })
                    )
            })
        });
        let scroll_420_admissions = take_enrich_queue_admissions();
        assert!(!scroll_420_admissions.is_empty());
        let first_scroll_visible: usize = scroll_420_admissions.iter().map(|&(vis, _)| vis).sum();
        assert!(first_scroll_visible > 0);
        assert_eq!(
            scroll_420_admissions
                .iter()
                .map(|&(_, off)| off)
                .sum::<usize>(),
            0
        );

        // Move one row farther (row 421): probes the newly exposed row with 0 offscreen probes
        // and MUST NOT re-spend the 256 offscreen budget.
        let newly_exposed = 420 + first_scroll_visible;
        browser.focus().list.scroll_to(
            ScrollTarget::Offset(Point::new(DevicePx(0.0), DevicePx(421.0 * row_h * scale))),
            ScrollBehavior::Instant,
        );
        pump_until(harness, Duration::from_secs(5), || {
            browser.read_untracked(|state| {
                matches!(state.tab().enrichment, Some(Enrichment::Complete { .. }))
                    && matches!(
                        state.tab().rows.get(newly_exposed),
                        Some(Row::File(entry)) if entry.details.children == Some(ChildCount { count: 1, truncated: false })
                    )
            })
        });
        let scroll_421_admissions = take_enrich_queue_admissions();
        assert!(!scroll_421_admissions.is_empty());
        assert_eq!(
            scroll_421_admissions
                .iter()
                .map(|&(_, off)| off)
                .sum::<usize>(),
            0
        );
        assert_eq!(sorting::sort_invocation_stats(), (0, 0));
    });
}

#[test]
fn watcher_reconcile_populates_child_count_for_newly_created_41st_folder() {
    use crate::entities::file::directory::ChildCount;
    use crate::entities::preferences::Preferences;
    use crate::pages::workspace::{navigation::EnrichmentRunner, projection::Rows};

    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join("watched-forty");
    std::fs::create_dir_all(&dir).expect("create watched root");
    for idx in 0..40 {
        std::fs::create_dir(dir.join(format!("folder-{idx:02}"))).expect("create folder");
    }

    let mut prefs = Preferences::default();
    prefs.files.watching.debounce_ms = 20;
    let dir_for_test = dir.clone();

    run_headless_browser(dir, prefs, move |browser, harness| {
        let id = Rows(browser).apply_tab_sort(|_| Sort {
            key: Key::Size,
            direction: Direction::Ascending,
        });
        EnrichmentRunner(browser).enrich_directory(id);
        pump_until(harness, Duration::from_secs(5), || {
            browser.read_untracked(|state| {
                matches!(
                    state.tab().enrichment,
                    Some(Enrichment::Complete { need, .. }) if need.is_full_budget()
                )
            })
        });
        assert_eq!(browser.read_untracked(|state| state.tab().rows.len()), 40);

        // Atomically move a populated 41st folder (with 2 children) into the watched directory
        // so the non-recursive watcher always observes the 2 children without a creation race.
        let staging = dir_for_test
            .parent()
            .expect("tempdir parent")
            .join("staging-folder-40");
        std::fs::create_dir(&staging).expect("create staging folder");
        std::fs::write(staging.join("a.txt"), "a").expect("write child a");
        std::fs::write(staging.join("b.txt"), "b").expect("write child b");
        let folder_41 = dir_for_test.join("folder-40");
        std::fs::rename(&staging, &folder_41).expect("move 41st folder into watched dir");

        pump_until(harness, Duration::from_secs(5), || {
            browser.read_untracked(|state| {
                state.tab().rows.len() == 41
                    && state.tab().rows.iter().any(|row| {
                        matches!(
                            row,
                            Row::File(entry)
                                if entry.path == folder_41
                                    && entry.details.children
                                        == Some(ChildCount {
                                            count: 2,
                                            truncated: false,
                                        })
                        )
                    })
            })
        });
    });
}

#[test]
fn raising_child_count_limit_live_reprobes_truncated_folder() {
    use crate::entities::file::directory::ChildCount;
    use crate::entities::preferences::Preferences;

    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join("live-limit");
    let folder = dir.join("three-kids");
    std::fs::create_dir_all(&folder).expect("create folder");
    for idx in 0..3 {
        std::fs::write(folder.join(format!("item-{idx}.txt")), "x").expect("write child");
    }

    let mut prefs = Preferences::default();
    prefs.files.enrichment.child_count_limit = 1;
    let folder_for_test = folder.clone();

    run_headless_browser(dir, prefs, move |browser, harness| {
        pump_until(harness, Duration::from_secs(5), || {
            browser.read_untracked(|state| {
                matches!(state.tab().enrichment, Some(Enrichment::Complete { .. }))
                    && state.tab().rows.iter().any(|row| {
                        matches!(
                            row,
                            Row::File(entry)
                                if entry.path == folder_for_test
                                    && entry.details.children
                                        == Some(ChildCount {
                                            count: 1,
                                            truncated: true,
                                        })
                        )
                    })
            })
        });

        // Raise child_count_limit live from 1 to 4 during the same visit.
        browser.edit_preferences(|prefs| {
            prefs.files.enrichment.child_count_limit = 4;
        });

        pump_until(harness, Duration::from_secs(5), || {
            browser.read_untracked(|state| {
                matches!(
                    state.tab().enrichment,
                    Some(Enrichment::Complete { need, .. }) if need.child_count_limit == 4
                ) && state.tab().rows.iter().any(|row| {
                    matches!(
                        row,
                        Row::File(entry)
                            if entry.path == folder_for_test
                                && entry.details.children
                                    == Some(ChildCount {
                                        count: 3,
                                        truncated: false,
                                    })
                    )
                })
            })
        });
    });
}

#[test]
fn refreshing_from_picker_publishes_one_dataset_to_open_workspaces() {
    use crate::{
        entities::{file::directory::MimeGeneration, preferences::Preferences},
        features::pick_files::{Filter, Options},
        pages::workspace::{
            shell::{Browser, keyboard::Keyboard},
            state::LaunchOptions,
        },
        shared::ui::actions::Command,
    };
    use std::rc::Rc;
    use zgui::reactive::Mounted;

    let dir = tempfile::tempdir().expect("fixture directory");
    let path = dir.path().to_owned();
    std::fs::write(path.join("first.txt"), b"text").expect("write fixture");
    std::fs::write(path.join("other.png"), b"").expect("write fixture");
    run_headless_browser(
        path.clone(),
        Preferences::default(),
        move |browser, harness| {
            let picker_window = browser.services().owner.with(Mounted::new);
            let picker = picker_window.with(|| {
                Browser::new(
                    Default::default(),
                    LaunchOptions {
                        places: Ok(Places::default()),
                        start: path.clone(),
                        home: path.clone(),
                        picker: Some(Options::new(
                            vec![Filter::from_spec("Text:*.txt").expect("filter")],
                            false,
                        )),
                    },
                    browser.services().volumes.clone(),
                    Rc::new(|_| {}),
                )
            });
            let dataset = |workspace: &Browser| {
                workspace.read_untracked(|state| {
                    state
                        .tab()
                        .navigation
                        .directory_entries()?
                        .first()
                        .map(|entry| entry.mime_generation.clone())
                })
            };
            pump_until(harness, Duration::from_secs(5), || {
                dataset(&picker).is_some()
            });
            let previous = dataset(browser).expect("browser's initial dataset");
            assert!(
                dataset(&picker)
                    .expect("picker's initial dataset")
                    .same(&previous)
            );
            assert_eq!(picker.read_untracked(|state| state.tab().rows.len()), 1);

            picker_window.with(|| {
                Keyboard(&picker).dispatch(Command::Refresh);
                Keyboard(&picker).dispatch(Command::Refresh);
            });
            pump_until(harness, Duration::from_secs(5), || {
                let current = MimeGeneration::current();
                !previous.same(&current)
                    && dataset(browser).is_some_and(|generation| generation.same(&current))
                    && dataset(&picker).is_some_and(|generation| generation.same(&current))
            });
            assert_eq!(picker.read_untracked(|state| state.tab().rows.len()), 1);
            picker_window.unmount();
        },
    );
}

#[test]
fn aborted_load_and_enrichment_clear_only_matching_active_work() {
    use std::sync::{Arc, Mutex};

    let places = Places::default();
    let dir_a = PathBuf::from("/tmp/abort-a");
    let dir_b = PathBuf::from("/tmp/abort-b");
    let mut tab = Tab::new(1, Location::from(dir_a.as_path()), &places, false);
    let scope = TaskScope::default();

    let loc_b = Location::from(dir_b.as_path());
    let req_1 = tab
        .navigation
        .prepare_open(loc_b, Some(dir_b), ReadOptions::default());
    tab.set_load_work(req_1.id(), scope.named_child("Load 1"));
    let req_2 = tab
        .navigation
        .prepare_open(Location::Recent, None, ReadOptions::default());
    tab.set_load_work(req_2.id(), scope.named_child("Load 2"));

    // Stale abort from req_1 must leave req_2 intact.
    assert!(!apply_aborted_load(&mut tab, &req_1));
    assert!(tab.navigation.is_current_request(&req_2));
    assert!(tab.has_active_load());

    // Current abort from req_2 clears pending state and load work.
    assert!(apply_aborted_load(&mut tab, &req_2));
    assert_eq!(tab.navigation.load_phase(), LoadPhase::Idle);
    assert!(!tab.has_active_load());

    // Enrichment abort clears matching (worker_id, revision) without clobbering a newer worker.
    let revision = tab.navigation.revision();
    let worker_1 = next_worker_id();
    let worker_2 = next_worker_id();
    tab.enrichment = Some(Enrichment::Running {
        worker_id: worker_2,
        revision,
        need: EnrichmentNeed::default(),
        completed: None,
        _work: scope.named_child("Enrich worker 2"),
        queue: Arc::new(Mutex::new(EnrichQueue::default())),
    });
    assert!(!apply_enrichment_aborted(&mut tab, worker_1, revision));
    assert!(tab.enrichment.is_some());
    assert!(apply_enrichment_aborted(&mut tab, worker_2, revision));
    assert!(tab.enrichment.is_none());
}

#[test]
fn background_unmounted_volume_updates_navigation_without_clobbering_active_chrome() {
    use std::ffi::OsString;
    use zgui::prelude::{GetUntracked as _, Set as _};

    use crate::entities::location::VolumeIdentity;
    use crate::entities::preferences::Preferences;
    use crate::pages::workspace::{
        navigation::Navigator,
        projection::rows::{Loaded, Rows},
        state::model::AddressPresentation,
    };

    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    let other = temp.path().join("other");
    std::fs::create_dir_all(&home).expect("create home");
    std::fs::create_dir_all(&other).expect("create other");
    let home_for_test = home.clone();

    run_headless_browser(home, Preferences::default(), move |browser, _harness| {
        let nav = Navigator(browser);
        let rows = Rows(browser);

        // Open a second tab, then return focus to tab 0 and start editing its address bar.
        let tab0_id = browser.read_untracked(|state| state.tab().id);
        nav.new_tab(Some(Location::from(other.as_path())));
        let tab1_id = browser.read_untracked(|state| state.tab().id);
        assert_ne!(tab0_id, tab1_id);
        nav.select_tab(0);

        let editing = AddressPresentation::Editing {
            original: home_for_test.display().to_string(),
        };
        browser.chrome().address_presentation.set(editing.clone());
        browser
            .inputs()
            .address
            .set("/typed/in/progress".to_owned());

        // Navigate the background tab to an unmounted volume.
        let unmounted = Location::Volume {
            identity: VolumeIdentity::Stable("missing-uuid".to_owned()),
            relative: OsString::new(),
        };
        nav.open_in_tab(tab1_id, unmounted.clone());

        // Background tab navigation coherently reflects the unmounted volume while active
        // tab's in-progress address edit stays untouched.
        browser.read_untracked(|state| {
            let bg = state
                .tabs
                .iter()
                .find(|tab| tab.id == tab1_id)
                .expect("background tab exists");
            assert_eq!(bg.navigation.location(), &unmounted);
            assert!(bg.navigation.path().is_none());
            assert!(matches!(bg.contents, Contents::Unavailable(_)));
        });
        assert_eq!(
            browser.chrome().address_presentation.get_untracked(),
            editing
        );
        assert_eq!(
            browser.inputs().address.get_untracked(),
            "/typed/in/progress"
        );

        // Stale collection finish returns `false`; current request returns `true`.
        let (stale_req, current_req) = browser.update(|state| {
            let bg = state.tab_by_id(tab1_id).expect("background tab");
            let r1 = bg
                .navigation
                .prepare_open(Location::Recent, None, ReadOptions::default());
            let r2 = bg
                .navigation
                .prepare_open(Location::Volumes, None, ReadOptions::default());
            (r1, r2)
        });
        assert!(!rows.finish_collection_load(tab1_id, &stale_req, Loaded::Recent(Vec::new())));
        assert!(rows.finish_collection_load(tab1_id, &current_req, Loaded::Volumes));

        // Reprojecting Contents::Directory with directory_entries() == None still notifies revision.
        let rev_before = browser.0.revision.get_untracked();
        browser
            .0
            .state
            .borrow_mut()
            .tab_by_id(tab1_id)
            .expect("bg")
            .contents = Contents::Directory;
        rows.reproject(tab1_id);
        assert!(browser.0.revision.get_untracked() > rev_before);
    });
}
