use super::*;

#[test]
fn tag_history_preserves_uri_and_rejects_stale_results() {
    let tag =
        crate::entities::location::scheme::parse("tags:/工作/设计").expect("parse tag location");
    let mut navigation = Navigation::<()>::new(Location::Recent, None);
    let old = navigation.prepare_open(tag.clone(), None, ReadOptions::default());
    let current = navigation.prepare_open(tag.clone(), None, ReadOptions::default());
    assert_eq!(
        navigation
            .finish_load(&old, Ok(None))
            .expect("finish stale load"),
        LoadOutcome::Stale
    );
    assert_eq!(
        navigation
            .finish_load(&current, Ok(None))
            .expect("finish current load"),
        LoadOutcome::Applied
    );
    assert_eq!(navigation.location(), &tag);
    assert!(navigation.path().is_none());
    assert!(!navigation.has_directory());
    assert_eq!(navigation.back_target(), Some((0, &Location::Recent)));
    assert_eq!(navigation.forward_target(), None);
    assert_eq!(navigation.back_entries(), vec![(0, Location::Recent)]);
    assert!(navigation.forward_entries().is_empty());
    let back = navigation
        .prepare_history(0, None, ReadOptions::default())
        .expect("prepare back navigation");
    navigation
        .finish_load(&back, Ok(None))
        .expect("finish back navigation");
    assert_eq!(navigation.location(), &Location::Recent);
    assert_eq!(navigation.back_target(), None);
    assert_eq!(navigation.forward_target(), Some((1, &tag)));
    assert!(navigation.back_entries().is_empty());
    assert_eq!(navigation.forward_entries(), vec![(1, tag.clone())]);
    let forward = navigation
        .prepare_history(1, None, ReadOptions::default())
        .expect("prepare forward navigation");
    navigation
        .finish_load(&forward, Ok(None))
        .expect("finish forward navigation");
    assert_eq!(navigation.location(), &tag);
}

#[test]
fn base_directory_loads_share_arc_snapshots_and_accept_in_place_updates() {
    let root = tempfile::tempdir().expect("create fixture directory");
    let folder = root.path().join("folder");
    std::fs::create_dir(&folder).expect("create folder");
    std::fs::write(folder.join("item.txt"), "hello").expect("write child item");

    let location = Location::from(root.path());
    let mut navigation = Navigation::<()>::new(location.clone(), Some(root.path().to_path_buf()));
    let request = navigation.prepare_open(
        location,
        Some(root.path().to_path_buf()),
        ReadOptions::default(),
    );
    let cancel = CancellationToken::new();
    let loaded = request.load_base(&cancel).expect("load base snapshot");
    assert_eq!(
        navigation
            .finish_load(&request, Ok(loaded))
            .expect("commit base snapshot"),
        LoadOutcome::Applied
    );

    let (rev, arc_snapshot) = navigation
        .directory_revision_snapshot()
        .expect("shared snapshot arc");
    assert_eq!(rev, navigation.revision());
    assert_eq!(
        arc_snapshot
            .entry_for_path(&folder)
            .and_then(|entry| entry.details.children),
        None
    );

    let full_snapshot = request
        .load()
        .expect("load full snapshot")
        .expect("local snapshot present");
    assert!(navigation.update_directory(navigation.revision(), full_snapshot));
    assert_eq!(
        navigation
            .directory_entries()
            .and_then(|entries| entries.iter().find(|entry| entry.path == folder))
            .and_then(|entry| entry.details.children),
        Some(directory::ChildCount {
            count: 1,
            truncated: false,
        })
    );
}

#[test]
fn load_requests_track_recent_visit_intent_across_initial_refresh_and_navigation() {
    let root = tempfile::tempdir().expect("create fixture directory");
    let pinned_dir = root.path().join("pinned");
    let child_dir = pinned_dir.join("child");
    std::fs::create_dir_all(&child_dir).expect("create pinned and child directories");

    let initial_location = Location::from(pinned_dir.as_path());
    let child_location = Location::from(child_dir.as_path());
    let mut navigation = Navigation::<()>::new(initial_location.clone(), Some(pinned_dir.clone()));

    let restored =
        navigation.prepare_initial(Some(pinned_dir.clone()), ReadOptions::default(), false);
    assert!(!restored.records_recent());

    let refresh_pending_restore =
        navigation.prepare_refresh(Some(pinned_dir.clone()), ReadOptions::default());
    assert!(!refresh_pending_restore.records_recent());

    let restored_snapshot = refresh_pending_restore
        .load()
        .expect("load restored pinned directory");
    assert_eq!(
        navigation
            .finish_load(&refresh_pending_restore, Ok(restored_snapshot))
            .expect("commit restored tab"),
        LoadOutcome::Applied
    );

    let later_refresh =
        navigation.prepare_refresh(Some(pinned_dir.clone()), ReadOptions::default());
    assert!(!later_refresh.records_recent());

    let user_open = navigation.prepare_open(
        child_location,
        Some(child_dir.clone()),
        ReadOptions::default(),
    );
    assert!(user_open.records_recent());
    let child_snapshot = user_open.load().expect("load child directory");
    assert_eq!(
        navigation
            .finish_load(&user_open, Ok(child_snapshot))
            .expect("commit child navigation"),
        LoadOutcome::Applied
    );

    let back = navigation
        .prepare_history(0, Some(pinned_dir.clone()), ReadOptions::default())
        .expect("prepare back navigation");
    assert!(back.records_recent());

    let mut opened_tab = Navigation::<()>::new(initial_location, Some(pinned_dir.clone()));
    let user_tab =
        opened_tab.prepare_initial(Some(pinned_dir.clone()), ReadOptions::default(), true);
    assert!(user_tab.records_recent());
    let refresh_pending_open = opened_tab.prepare_refresh(Some(pinned_dir), ReadOptions::default());
    assert!(refresh_pending_open.records_recent());
}

#[test]
fn progressive_partial_loads_commit_route_once_and_keep_loading_until_finish() {
    let root = tempfile::tempdir().expect("create fixture directory");
    let start_dir = root.path().join("start");
    let slow_dir = root.path().join("slow");
    std::fs::create_dir_all(&start_dir).expect("create start directory");
    std::fs::create_dir_all(&slow_dir).expect("create slow directory");
    for index in 0..6 {
        std::fs::write(slow_dir.join(format!("item-{index:02}.txt")), "x").expect("write item");
    }

    let start_loc = Location::from(start_dir.as_path());
    let slow_loc = Location::from(slow_dir.as_path());
    let mut navigation = Navigation::<()>::new(start_loc.clone(), Some(start_dir.clone()));
    let initial = navigation.prepare_initial(Some(start_dir.clone()), ReadOptions::default(), true);
    let initial_snap = initial.load().expect("load start");
    navigation
        .finish_load(&initial, Ok(initial_snap))
        .expect("commit start");
    assert_eq!(navigation.history_len(), 1);

    let stale = navigation.prepare_open(
        slow_loc.clone(),
        Some(slow_dir.clone()),
        ReadOptions::default(),
    );
    let request = navigation.prepare_open(
        slow_loc.clone(),
        Some(slow_dir.clone()),
        ReadOptions::default(),
    );
    let cancel = CancellationToken::new();
    let mut partials = Vec::new();
    let final_snap = request
        .load_base_streaming(
            directory::StreamOptions {
                initial_delay: std::time::Duration::ZERO,
                interval: std::time::Duration::ZERO,
                min_entries: 2,
            },
            &cancel,
            |partial| partials.push(partial),
        )
        .expect("stream slow directory")
        .expect("local snapshot");
    assert!(partials.len() >= 2);

    // Stale requests are rejected without mutating route or loading state.
    assert_eq!(
        navigation.apply_partial_load(&stale, Arc::clone(&partials[0])),
        PartialLoadOutcome::Stale
    );
    assert_eq!(navigation.location(), &start_loc);
    assert!(!navigation.had_partial_commit(&request));

    // First partial commits the history entry once while keeping `is_loading()` true
    // and transitioning `load_phase()` from `PendingInitial` to `StreamingPartial`.
    assert_eq!(
        navigation.load_phase(),
        LoadPhase::PendingInitial(slow_loc.clone())
    );
    assert_eq!(
        navigation.apply_partial_load(&request, Arc::clone(&partials[0])),
        PartialLoadOutcome::FirstCommit
    );
    assert!(navigation.is_loading());
    assert_eq!(
        navigation.load_phase(),
        LoadPhase::StreamingPartial(slow_loc.clone())
    );
    assert!(navigation.had_partial_commit(&request));
    assert_eq!(navigation.location(), &slow_loc);
    assert_eq!(navigation.history_len(), 2);
    assert_eq!(
        navigation.directory_entry_count(),
        Some(partials[0].entries.len())
    );

    // Subsequent partials update the snapshot in place without pushing duplicate history visits.
    assert_eq!(
        navigation.apply_partial_load(&request, Arc::clone(&partials[1])),
        PartialLoadOutcome::Updated
    );
    assert!(navigation.is_loading());
    assert_eq!(
        navigation.load_phase(),
        LoadPhase::StreamingPartial(slow_loc.clone())
    );
    assert_eq!(navigation.history_len(), 2);
    assert_eq!(
        navigation.directory_entry_count(),
        Some(partials[1].entries.len())
    );

    // Final completion clears `is_loading()` and keeps history length at 2.
    assert_eq!(
        navigation
            .finish_load(&request, Ok(Some(final_snap)))
            .expect("finish streamed load"),
        LoadOutcome::Applied
    );
    assert!(!navigation.is_loading());
    assert_eq!(navigation.load_phase(), LoadPhase::Idle);
    assert!(!navigation.had_partial_commit(&request));
    assert_eq!(navigation.history_len(), 2);
    assert_eq!(navigation.directory_entry_count(), Some(6));

    // Cancelling during `StreamingPartial` returns to `Idle` while keeping streamed rows.
    let cancel_req = navigation.prepare_refresh(Some(slow_dir), ReadOptions::default());
    assert_eq!(
        navigation.load_phase(),
        LoadPhase::PendingInitial(slow_loc.clone())
    );
    assert_eq!(
        navigation.apply_partial_load(&cancel_req, Arc::clone(&partials[0])),
        PartialLoadOutcome::FirstCommit
    );
    assert_eq!(
        navigation.load_phase(),
        LoadPhase::StreamingPartial(slow_loc)
    );
    navigation.cancel_pending();
    assert_eq!(navigation.load_phase(), LoadPhase::Idle);
    assert!(!navigation.is_loading());
    assert_eq!(
        navigation.directory_entry_count(),
        Some(partials[0].entries.len())
    );
}

#[test]
fn history_transitions_compact_outgoing_visit_and_release_50k_backing() {
    use crate::shared::lib::selection::{Selection, SelectionBacking};

    #[derive(Default)]
    struct TestView {
        selection: Selection<PathBuf>,
    }

    impl HistoryView for TestView {
        fn compact_for_history(&mut self) {
            self.selection.compact();
        }
    }

    const COUNT: usize = 50_000;
    let dir_a = PathBuf::from("/tmp/nav-compact-a");
    let dir_b = PathBuf::from("/tmp/nav-compact-b");
    let loc_a = Location::from(dir_a.as_path());
    let loc_b = Location::from(dir_b.as_path());

    let mut navigation = Navigation::<TestView>::new(loc_a.clone(), Some(dir_a.clone()));
    let backing_a = SelectionBacking::from_items(
        (0..COUNT).map(|idx| dir_a.join(format!("file-{idx:05}.txt"))),
    );
    let weak_a = Arc::downgrade(&backing_a);

    navigation
        .view_mut()
        .selection
        .set_range(&backing_a, 10, 11);
    assert!(navigation.view().selection.is_range());
    assert_eq!(Arc::strong_count(&backing_a), 2);

    // Refreshing the same visit preserves the O(1) range without compacting.
    let refresh = navigation.prepare_refresh(None, ReadOptions::default());
    assert_eq!(
        navigation
            .finish_load(&refresh, Ok(None))
            .expect("refresh commit"),
        LoadOutcome::Applied
    );
    assert!(navigation.view().selection.is_range());
    assert_eq!(Arc::strong_count(&backing_a), 2);

    // Navigating into a new location compacts visit 0 before advancing history_index.
    let open_b = navigation.prepare_open(loc_b, None, ReadOptions::default());
    assert_eq!(
        navigation
            .finish_load(&open_b, Ok(None))
            .expect("open dir_b"),
        LoadOutcome::Applied
    );
    let visit_a = navigation.history_view(0).expect("visit 0 retained");
    assert!(!visit_a.selection.is_range());
    assert_eq!(
        visit_a.selection.as_slice(),
        &[dir_a.join("file-00010.txt"), dir_a.join("file-00011.txt")]
    );
    assert_eq!(Arc::strong_count(&backing_a), 1);
    drop(backing_a);
    assert!(
        weak_a.upgrade().is_none(),
        "outgoing history visit must release the 50,000-key SelectionBacking"
    );

    // Navigating back via history also compacts the outgoing visit 1.
    let backing_b = SelectionBacking::from_items(
        (0..COUNT).map(|idx| dir_b.join(format!("item-{idx:05}.txt"))),
    );
    let weak_b = Arc::downgrade(&backing_b);
    navigation
        .view_mut()
        .selection
        .set_range(&backing_b, 200, 201);
    assert_eq!(Arc::strong_count(&backing_b), 2);

    let back = navigation
        .prepare_history(0, None, ReadOptions::default())
        .expect("prepare back");
    assert_eq!(
        navigation
            .finish_load(&back, Ok(None))
            .expect("back commit"),
        LoadOutcome::Applied
    );
    let visit_b = navigation.history_view(1).expect("visit 1 retained");
    assert!(!visit_b.selection.is_range());
    assert_eq!(
        visit_b.selection.as_slice(),
        &[dir_b.join("item-00200.txt"), dir_b.join("item-00201.txt")]
    );
    assert_eq!(Arc::strong_count(&backing_b), 1);
    drop(backing_b);
    assert!(
        weak_b.upgrade().is_none(),
        "back navigation must release the departed visit's SelectionBacking"
    );
}
