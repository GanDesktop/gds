use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc as std_mpsc},
    time::Duration,
};

use gds::service::task_manager::{Scope as TaskScope, Supervisor};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{
    EnrichMessage, EnrichPlan, EnrichQueue, Enrichment, EnrichmentBatchApply,
    EnrichmentBatchOutcome, EnrichmentContext, EnrichmentNeed, EnrichmentStartPlan, Entry,
    ProbeConfig, apply_enrichment_batch, directory, enrichment_need_of, next_worker_id,
    plan_enrichment, run_enrichment_worker, viewport_entries_from,
};
use crate::{
    entities::{
        file::{
            ViewMode,
            columns::Column,
            directory::{ChildCount, EntryDetails, EntryKind, ProbeBudget, ReadOptions},
            sorting,
        },
        location::{Location, places::Places},
    },
    pages::workspace::{
        projection::geometry::Grid,
        state::model::{Row, RowKey, Tab},
    },
    shared::lib::selection::SelectionBacking,
};

fn unprobed_dir_snapshot(count: usize) -> directory::DirectorySnapshot {
    let entries: Vec<Entry> = (0..count)
        .map(|index| {
            let name = format!("dir-{index:04}");
            Entry::new(
                PathBuf::from(format!("/tmp/{name}")),
                OsString::from(&name),
                EntryKind::Directory,
                None,
                None,
                EntryDetails::default(),
            )
        })
        .collect();
    directory::DirectorySnapshot {
        mime_generation: crate::entities::file::directory::MimeGeneration::fixture_empty(),
        path: PathBuf::from("/tmp"),
        entries: entries.into(),
        warnings: Vec::new(),
        options: ReadOptions::default(),
    }
}

fn probed_dir_entry(entry: &Entry, count: u32, truncated: bool) -> Entry {
    Entry::new(
        entry.path.clone(),
        entry.name.clone(),
        EntryKind::Directory,
        None,
        None,
        EntryDetails {
            children: Some(ChildCount { count, truncated }),
            ..EntryDetails::default()
        },
    )
}

#[test]
fn prioritize_viewport_sheds_transient_scroll_items_under_bounded_budget() {
    let snapshot = unprobed_dir_snapshot(300);
    let need = EnrichmentNeed {
        children: true,
        budget: ProbeBudget::Bounded(0),
        ..Default::default()
    };
    let custom_limit = 64usize;
    let mut queue = EnrichQueue::new(
        &snapshot,
        &[],
        need,
        custom_limit,
        directory::DEFAULT_BATCH_SIZE,
    );
    assert!(queue.is_empty());

    // Simulate rapid scrolling across 10 viewports (200 entries total).
    for step in 0..10 {
        let start = step * 20;
        queue.prioritize_viewport(&snapshot.entries[start..start + 20], need);
    }

    let mut popped = Vec::new();
    while let Some(batch) = queue.pop_batch() {
        assert!(batch.is_viewport);
        popped.extend(batch.entries);
    }
    assert_eq!(popped.len(), custom_limit);
    // Most recent viewport (180..200) is popped first; earliest scrolled-past items (0..20) were shed.
    assert_eq!(popped[0].path, snapshot.entries[180].path);
    assert!(
        !popped
            .iter()
            .any(|entry| entry.path == snapshot.entries[0].path)
    );

    // Revisiting an earlier shed viewport later can still enqueue and probe it cleanly.
    queue.prioritize_viewport(&snapshot.entries[0..10], need);
    let Some(revisited) = queue.pop_batch() else {
        panic!("expected revisited viewport batch");
    };
    assert_eq!(revisited.entries.len(), 10);
    assert_eq!(revisited.entries[0].path, snapshot.entries[0].path);
}

#[test]
fn prioritize_viewport_retains_overflow_in_backlog_under_full_budget() {
    let snapshot = unprobed_dir_snapshot(200);
    let need = EnrichmentNeed {
        children: true,
        budget: ProbeBudget::Full,
        ..Default::default()
    };
    let mut queue = EnrichQueue::new(
        &snapshot,
        &[],
        need,
        directory::DEFAULT_PRIORITY_LIMIT,
        directory::DEFAULT_BATCH_SIZE,
    );

    for step in 0..10 {
        let start = step * 20;
        queue.prioritize_viewport(&snapshot.entries[start..start + 20], need);
    }

    let mut popped = Vec::new();
    while let Some(batch) = queue.pop_batch() {
        popped.extend(batch.entries);
    }
    // Every unique entry is dispatched exactly once under Full budget.
    assert_eq!(popped.len(), 200);
    assert_eq!(popped[0].path, snapshot.entries[180].path);
}

#[test]
fn enrichment_need_switches_to_full_budget_for_metadata_sorts() {
    let places = Places::default();
    let mut tab = Tab::new(
        1,
        Location::from(PathBuf::from("/tmp").as_path()),
        &places,
        false,
    );
    tab.mode = ViewMode::List;
    tab.columns.show(Column::Size);
    tab.columns.show(Column::Type);
    tab.sort = sorting::Sort {
        key: sorting::Key::Name,
        direction: sorting::Direction::Ascending,
    };

    let (need, sort_dep) = enrichment_need_of(
        &tab,
        EnrichmentContext {
            probe_budget: 50,
            content_probing: true,
            child_count_limit: 4,
            details_open: false,
            has_picker_filter: false,
        },
    );
    assert!(need.children);
    assert!(need.content);
    assert!(need.symlinks);
    assert_eq!(need.child_count_limit, 4);
    assert_eq!(need.budget, ProbeBudget::Bounded(50));
    assert!(!sort_dep);

    let (no_probe_need, _) = enrichment_need_of(
        &tab,
        EnrichmentContext {
            probe_budget: 50,
            content_probing: false,
            child_count_limit: 4,
            details_open: false,
            has_picker_filter: false,
        },
    );
    assert!(no_probe_need.children);
    assert!(!no_probe_need.content);
    assert!(no_probe_need.symlinks);

    tab.sort.key = sorting::Key::DetailedType;
    let (sort_need, sort_dep) = enrichment_need_of(
        &tab,
        EnrichmentContext {
            probe_budget: 50,
            content_probing: true,
            child_count_limit: 4,
            details_open: false,
            has_picker_filter: false,
        },
    );
    assert_eq!(sort_need.budget, ProbeBudget::Full);
    assert!(sort_dep);
}

#[test]
fn viewport_entries_from_slices_list_and_grid_rows() {
    let places = Places::default();
    let mut tab = Tab::new(
        1,
        Location::from(PathBuf::from("/tmp").as_path()),
        &places,
        false,
    );
    let snap = unprobed_dir_snapshot(40);
    tab.rows = snap.entries.iter().cloned().map(Row::File).collect();
    let grid = Grid::new(800.0, 1.0);

    tab.mode = ViewMode::List;
    let list_slice = viewport_entries_from(&tab, &grid, 1.0, 40.0, 120.0, 80.0);
    assert_eq!(list_slice.len(), 3);
    assert_eq!(list_slice[0].path, snap.entries[2].path);

    tab.mode = ViewMode::Grid;
    let grid_slice = viewport_entries_from(&tab, &grid, 1.0, 40.0, grid.row_height, 0.0);
    assert!(!grid_slice.is_empty());
    assert_eq!(grid_slice[0].path, snap.entries[0].path);
}

#[test]
fn viewport_scroll_passes_preserve_cumulative_offscreen_budget_across_700_entries() {
    let snapshot = unprobed_dir_snapshot(700);
    let revision = 11u64;
    let base_need = EnrichmentNeed {
        children: true,
        desktop_entries: true,
        child_count_limit: directory::DEFAULT_CHILD_COUNT_LIMIT,
        budget: ProbeBudget::Bounded(256),
        ..EnrichmentNeed::default()
    };

    // 1. Initial pass queues 16 visible + 256 offscreen and records 256 coverage.
    let initial_viewport: Vec<PathBuf> = snapshot.entries[0..16]
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    let EnrichmentStartPlan::Start {
        queue_need,
        covered_need,
        completed,
    } = plan_enrichment(
        revision,
        &snapshot,
        &initial_viewport,
        base_need,
        None,
        false,
    )
    else {
        panic!("expected initial Start plan");
    };
    assert_eq!(queue_need.budget, ProbeBudget::Bounded(256));
    assert_eq!(covered_need.budget, ProbeBudget::Bounded(256));
    assert_eq!(completed, None);
    let initial_queue = EnrichQueue::new(
        &snapshot,
        &initial_viewport,
        queue_need,
        directory::DEFAULT_PRIORITY_LIMIT,
        directory::DEFAULT_BATCH_SIZE,
    );
    assert_eq!(initial_queue.counts(), (16, 256));

    // 2. After initial pass completes, scrolling to row 420 schedules 16 visible and 0 offscreen,
    // while keeping covered_need = Bounded(256) (never overwriting it with Bounded(0)).
    let done_initial = Enrichment::Complete {
        revision,
        need: covered_need,
    };
    let scroll_420: Vec<PathBuf> = snapshot.entries[420..436]
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    let EnrichmentStartPlan::Start {
        queue_need: scroll_queue_need,
        covered_need: scroll_covered,
        completed: scroll_completed,
    } = plan_enrichment(
        revision,
        &snapshot,
        &scroll_420,
        base_need,
        Some(&done_initial),
        true,
    )
    else {
        panic!("expected viewport-only Start plan at row 420");
    };
    assert_eq!(scroll_queue_need.budget, ProbeBudget::Bounded(0));
    assert_eq!(scroll_covered.budget, ProbeBudget::Bounded(256));
    assert_eq!(scroll_completed, Some(covered_need));
    let scroll_queue = EnrichQueue::new(
        &snapshot,
        &scroll_420,
        scroll_queue_need,
        directory::DEFAULT_PRIORITY_LIMIT,
        directory::DEFAULT_BATCH_SIZE,
    );
    assert_eq!(scroll_queue.counts(), (16, 0));

    // 3. Moving one row farther (421..437) while running reuses the running viewport queue
    // without starting a fresh 256-offscreen pass.
    let scope = TaskScope::default();
    let running_scroll = Enrichment::Running {
        worker_id: next_worker_id(),
        revision,
        need: scroll_covered,
        completed: scroll_completed,
        _work: scope.named_child("Viewport scroll worker"),
        queue: Arc::new(Mutex::new(scroll_queue)),
    };
    let scroll_421: Vec<PathBuf> = snapshot.entries[421..437]
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    assert_eq!(
        plan_enrichment(
            revision,
            &snapshot,
            &scroll_421,
            base_need,
            Some(&running_scroll),
            false,
        ),
        EnrichmentStartPlan::ReuseRunning {
            prioritize_viewport: true,
            need: scroll_covered,
        }
    );

    // 4. After the scroll worker completes, moving to row 421 STILL queues 0 offscreen entries.
    let done_scroll = Enrichment::Complete {
        revision,
        need: scroll_covered,
    };
    let EnrichmentStartPlan::Start {
        queue_need: next_queue_need,
        covered_need: next_covered,
        ..
    } = plan_enrichment(
        revision,
        &snapshot,
        &scroll_421,
        base_need,
        Some(&done_scroll),
        true,
    )
    else {
        panic!("expected viewport-only Start plan after completion");
    };
    assert_eq!(next_queue_need.budget, ProbeBudget::Bounded(0));
    assert_eq!(next_covered.budget, ProbeBudget::Bounded(256));
    let next_queue = EnrichQueue::new(
        &snapshot,
        &scroll_421,
        next_queue_need,
        directory::DEFAULT_PRIORITY_LIMIT,
        directory::DEFAULT_BATCH_SIZE,
    );
    assert_eq!(next_queue.counts(), (16, 0));

    // 5. Raising probe_budget live from 256 to 300 queues only the delta (44 offscreen entries).
    let raised_budget = EnrichmentNeed {
        budget: ProbeBudget::Bounded(300),
        ..base_need
    };
    let EnrichmentStartPlan::Start {
        queue_need: delta_need,
        covered_need: raised_covered,
        ..
    } = plan_enrichment(
        revision,
        &snapshot,
        &scroll_421,
        raised_budget,
        Some(&done_scroll),
        false,
    )
    else {
        panic!("expected delta Start plan for raised probe_budget");
    };
    assert_eq!(delta_need.budget, ProbeBudget::Bounded(44));
    assert_eq!(raised_covered.budget, ProbeBudget::Bounded(300));
}

#[test]
fn fast_viewport_batch_flushes_before_stalled_offscreen_batch_finishes() {
    let snapshot = unprobed_dir_snapshot(4);
    let viewport_path = snapshot.entries[0].path.clone();
    let offscreen_path = snapshot.entries[1].path.clone();

    let need = EnrichmentNeed {
        children: true,
        budget: ProbeBudget::Bounded(1),
        ..EnrichmentNeed::default()
    };
    // batch_size = 1 produces 1 viewport batch (entry 0) and 1 offscreen batch (entry 1).
    let queue = EnrichQueue::new(&snapshot, std::slice::from_ref(&viewport_path), need, 16, 1);
    assert_eq!(queue.counts(), (1, 1));

    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let scope = supervisor.scope();
    let cancel = CancellationToken::new();
    let (tx, mut rx) = mpsc::unbounded_channel();

    let (offscreen_started_tx, offscreen_started_rx) = std_mpsc::channel::<()>();
    let (release_offscreen_tx, release_offscreen_rx) = std_mpsc::channel::<()>();
    let release_offscreen_rx = Arc::new(Mutex::new(release_offscreen_rx));
    let stalled_path = offscreen_path.clone();

    let probe_fn = Arc::new(
        move |entries: &[Entry], _probe: ProbeConfig, _cancel: &CancellationToken| {
            let mut out = Vec::with_capacity(entries.len());
            for entry in entries {
                if entry.path == stalled_path {
                    let _ = offscreen_started_tx.send(());
                    let _ = release_offscreen_rx
                        .lock()
                        .expect("release gate lock")
                        .recv();
                    out.push(probed_dir_entry(entry, 9, false));
                } else {
                    out.push(probed_dir_entry(entry, 3, false));
                }
            }
            Ok(out)
        },
    );

    let plan = EnrichPlan {
        worker_id: 7,
        revision: 42,
        probe_need: need,
        covered_need: need,
        queue: Arc::new(Mutex::new(queue)),
        preferred_locale: None,
        max_concurrent_batches: 2,
        child_count_limit: directory::DEFAULT_CHILD_COUNT_LIMIT,
        coalesce_ms: 5_000,
        reorder_coalesce_ms: 5_000,
        coalesce_max_updates: 512,
        reorder_relevant: false,
    };

    let worker_scope = scope.clone();
    let worker_cancel = cancel.clone();
    drop(scope.spawn_named(
        "Test enrichment worker",
        run_enrichment_worker(plan, worker_scope, worker_cancel, tx, probe_fn),
    ));

    // Confirm the slow offscreen batch is actively executing and blocked on its gate.
    offscreen_started_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("offscreen batch entered blocking slot");

    // The fast viewport batch must arrive immediately on `rx` even while the offscreen slot
    // remains stalled AND the coalesce window is 5 seconds.
    let first_msg = supervisor
        .block_on(async { tokio::time::timeout(Duration::from_secs(3), rx.recv()).await })
        .expect("block_on viewport batch")
        .expect("timed out waiting for immediate viewport batch")
        .expect("viewport batch message");
    match first_msg {
        EnrichMessage::Batch {
            worker_id,
            revision,
            updates,
            ..
        } => {
            assert_eq!(worker_id, 7);
            assert_eq!(revision, 42);
            assert_eq!(updates.len(), 1);
            assert_eq!(updates[0].path, viewport_path);
            assert_eq!(
                updates[0].details.children,
                Some(ChildCount {
                    count: 3,
                    truncated: false,
                })
            );
        }
        EnrichMessage::Done { .. } => panic!("expected viewport Batch before Done"),
    }

    // Offscreen batch is still blocked so nothing else has arrived yet.
    assert!(rx.try_recv().is_err());

    // Releasing the stalled offscreen batch delivers its update followed by Done.
    release_offscreen_tx
        .send(())
        .expect("release stalled offscreen batch");
    let second_msg = supervisor
        .block_on(async { tokio::time::timeout(Duration::from_secs(3), rx.recv()).await })
        .expect("block_on offscreen batch")
        .expect("timed out waiting for offscreen batch")
        .expect("offscreen batch message");
    match second_msg {
        EnrichMessage::Batch { updates, .. } => {
            assert_eq!(updates.len(), 1);
            assert_eq!(updates[0].path, offscreen_path);
            assert_eq!(
                updates[0].details.children,
                Some(ChildCount {
                    count: 9,
                    truncated: false,
                })
            );
        }
        EnrichMessage::Done { .. } => panic!("expected offscreen Batch before Done"),
    }

    let done_msg = supervisor
        .block_on(async { tokio::time::timeout(Duration::from_secs(3), rx.recv()).await })
        .expect("block_on Done")
        .expect("timed out waiting for Done")
        .expect("Done message");
    assert!(matches!(
        done_msg,
        EnrichMessage::Done {
            worker_id: 7,
            revision: 42,
            ..
        }
    ));
}

#[test]
fn in_place_enrichment_updates_rows_without_rebuilding_backing_or_notifying_offscreen() {
    let snap = Arc::new(unprobed_dir_snapshot(30));
    let places = Places::default();
    let mut tab = Tab::new(
        1,
        Location::from(PathBuf::from("/tmp").as_path()),
        &places,
        false,
    );
    let req =
        tab.navigation
            .prepare_initial(Some(PathBuf::from("/tmp")), ReadOptions::default(), true);
    tab.navigation
        .finish_load(&req, Ok(Some(Arc::clone(&snap))))
        .expect("commit snapshot");
    tab.rows = snap.entries.iter().cloned().map(Row::File).collect();
    tab.backing = SelectionBacking::from_items(tab.rows.iter().map(Row::key));
    let backing_before = Arc::clone(&tab.backing);
    let revision = tab.navigation.revision();

    let worker_id = next_worker_id();
    let scope = TaskScope::default();
    tab.enrichment = Some(Enrichment::Running {
        worker_id,
        revision,
        need: EnrichmentNeed {
            children: true,
            ..EnrichmentNeed::default()
        },
        completed: None,
        _work: scope.named_child("In-place enrich test"),
        queue: Arc::new(Mutex::new(EnrichQueue::default())),
    });

    sorting::reset_sort_invocation_stats();

    // 1. Offscreen unselected row updates `tab.rows[20]` in place, keeps `tab.backing`, and
    // returns `NoChange` (skipping redundant UI repaint).
    let offscreen_update = probed_dir_entry(&snap.entries[20], 5, false);
    let offscreen_outcome = apply_enrichment_batch(
        &mut tab,
        EnrichmentBatchApply {
            worker_id,
            revision,
            updates: std::slice::from_ref(&offscreen_update),
            reorder_relevant: false,
            picker: None,
            viewport_range: 0..10,
            is_active: true,
        },
    );
    assert_eq!(offscreen_outcome, EnrichmentBatchOutcome::NoChange);
    assert!(Arc::ptr_eq(&tab.backing, &backing_before));
    assert_eq!(sorting::sort_invocation_stats(), (0, 0));
    match &tab.rows[20] {
        Row::File(entry) => assert_eq!(
            entry.details.children,
            Some(ChildCount {
                count: 5,
                truncated: false,
            })
        ),
        _ => panic!("expected file row"),
    }

    // 2. Offscreen SELECTED row returns `Changed` so the Details pane refreshes.
    let selected_key = RowKey::Local(snap.entries[25].path.clone());
    tab.navigation.view_mut().selection.set_single(selected_key);
    let selected_update = probed_dir_entry(&snap.entries[25], 12, false);
    let selected_outcome = apply_enrichment_batch(
        &mut tab,
        EnrichmentBatchApply {
            worker_id,
            revision,
            updates: std::slice::from_ref(&selected_update),
            reorder_relevant: false,
            picker: None,
            viewport_range: 0..10,
            is_active: true,
        },
    );
    assert_eq!(selected_outcome, EnrichmentBatchOutcome::Changed);
    assert!(Arc::ptr_eq(&tab.backing, &backing_before));
    assert_eq!(sorting::sort_invocation_stats(), (0, 0));

    // 3. Visible viewport row returns `Changed` without calling reproject or rebuilding backing.
    let visible_update = probed_dir_entry(&snap.entries[3], 8, false);
    let visible_outcome = apply_enrichment_batch(
        &mut tab,
        EnrichmentBatchApply {
            worker_id,
            revision,
            updates: std::slice::from_ref(&visible_update),
            reorder_relevant: false,
            picker: None,
            viewport_range: 0..10,
            is_active: true,
        },
    );
    assert_eq!(visible_outcome, EnrichmentBatchOutcome::Changed);
    assert!(Arc::ptr_eq(&tab.backing, &backing_before));
    assert_eq!(sorting::sort_invocation_stats(), (0, 0));

    // 4. Switching to `Key::Size` requires `Reproject` when child counts change.
    tab.sort.key = sorting::Key::Size;
    let size_update = probed_dir_entry(&snap.entries[4], 2, false);
    let size_outcome = apply_enrichment_batch(
        &mut tab,
        EnrichmentBatchApply {
            worker_id,
            revision,
            updates: std::slice::from_ref(&size_update),
            reorder_relevant: true,
            picker: None,
            viewport_range: 0..10,
            is_active: true,
        },
    );
    assert_eq!(size_outcome, EnrichmentBatchOutcome::Reproject);
}
