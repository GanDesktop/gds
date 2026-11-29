use std::{cell::Cell, rc::Rc};

use tokio_util::sync::CancellationToken;

use super::{BackgroundTask, BackgroundTasks, FILES_TASK_KEY, TRASH_TASK_KEY, remote_task_key};

#[test]
fn concurrent_tasks_preserve_insertion_order_and_cancel_independently() {
    let mut tasks = BackgroundTasks::default();
    let files_token = CancellationToken::new();
    let trash_token = CancellationToken::new();
    let remote_token = CancellationToken::new();
    let remote_key = remote_task_key(7);
    let callback_hits = Rc::new(Cell::new(0usize));
    let hits_ref = Rc::clone(&callback_hits);

    assert!(tasks.begin(FILES_TASK_KEY, "Copying 4 items", files_token.clone()));
    assert!(!tasks.begin(FILES_TASK_KEY, "Duplicate copy", CancellationToken::new()));
    assert!(tasks.begin(TRASH_TASK_KEY, "Emptying Trash", trash_token.clone()));
    tasks.upsert(
        BackgroundTask::new(remote_key.clone(), "sftp://host/srv", remote_token.clone())
            .with_detail("archive.tar.zst")
            .with_progress(0.4)
            .with_on_cancel(move || hits_ref.set(hits_ref.get() + 1)),
    );

    assert_eq!(tasks.len(), 3);
    assert_eq!(tasks.items()[0].key, FILES_TASK_KEY);
    assert_eq!(tasks.items()[1].key, TRASH_TASK_KEY);
    assert_eq!(tasks.items()[2].key, remote_key);
    assert_eq!(
        tasks.items()[2].display_label(),
        "sftp://host/srv — archive.tar.zst"
    );
    assert_eq!(tasks.items()[2].progress_percent(), Some(40));

    assert!(tasks.update_progress(
        TRASH_TASK_KEY,
        Some("Purging Trash".to_owned()),
        Some("notes.txt".to_owned()),
        Some(0.75),
    ));
    assert_eq!(
        tasks.items()[1].display_label(),
        "Purging Trash — notes.txt"
    );
    assert_eq!(tasks.items()[1].progress_percent(), Some(75));

    assert!(tasks.cancel(&remote_key));
    assert!(tasks.cancel(&remote_key));
    assert_eq!(callback_hits.get(), 1);
    assert!(remote_token.is_cancelled());
    assert!(!files_token.is_cancelled());
    assert!(!trash_token.is_cancelled());

    let finished = tasks.finish(TRASH_TASK_KEY).expect("trash task existed");
    assert_eq!(finished.key, TRASH_TASK_KEY);
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks.items()[0].key, FILES_TASK_KEY);
    assert_eq!(tasks.items()[1].key, remote_key);

    tasks.sync(remote_key.clone(), None);
    assert_eq!(tasks.len(), 1);
    tasks.cancel_all();
    assert!(files_token.is_cancelled());
}

#[test]
fn fifty_thousand_row_tab_selected_lookup_and_history_compaction() {
    use std::{path::PathBuf, sync::Arc};

    use crate::{
        entities::{
            file::directory::{Entry, EntryDetails, EntryKind, ReadOptions},
            location::{Location, navigation::LoadOutcome, places::Places},
        },
        pages::workspace::state::model::{Row, RowKey, Tab, take_row_key_calls},
        shared::lib::selection::SelectionBacking,
    };

    const COUNT: usize = 50_000;
    let dir_a = PathBuf::from("/tmp/files-model-50k");
    let dir_b = PathBuf::from("/tmp/files-model-empty");
    let places = Places::default();
    let mut tab = Tab::new(1, Location::from(dir_a.as_path()), &places, false);

    tab.rows = (0..COUNT)
        .map(|index| {
            let name = format!("entry-{index:05}.txt");
            Row::File(Entry::new(
                dir_a.join(&name),
                name.into(),
                EntryKind::File,
                Some(index as u64),
                None,
                EntryDetails::default(),
            ))
        })
        .collect();
    tab.backing = SelectionBacking::from_items(tab.rows.iter().map(Row::key));

    // Reset the test-only Row::key call counter after fixture setup.
    let _ = take_row_key_calls();

    // 1. Single-item lookup resolves via backing.position in O(1) with zero Row::key calls.
    let single_key = tab.backing.items()[37_500].clone();
    tab.navigation
        .view_mut()
        .selection
        .set_single(single_key.clone());
    let selected = tab.selected();
    assert_eq!(
        take_row_key_calls(),
        0,
        "single-item Tab::selected must not call Row::key"
    );
    assert_eq!(selected.len(), 1);
    assert_eq!(
        selected[0].path(),
        Some(dir_a.join("entry-37500.txt").as_path())
    );

    // 2. Non-contiguous multi-item lookup preserves display order with zero Row::key calls.
    let keys = [
        tab.backing.items()[42_000].clone(),
        tab.backing.items()[17].clone(),
        tab.backing.items()[12_345].clone(),
    ];
    tab.navigation.view_mut().selection.replace(keys);
    let _ = take_row_key_calls();
    let selected = tab.selected();
    assert_eq!(take_row_key_calls(), 0);
    let paths: Vec<_> = selected.iter().filter_map(Row::path).collect();
    assert_eq!(
        paths,
        vec![
            dir_a.join("entry-00017.txt").as_path(),
            dir_a.join("entry-12345.txt").as_path(),
            dir_a.join("entry-42000.txt").as_path(),
        ]
    );

    // 3. Full 50,000-row range visit_selected performs zero Row::key calls.
    let backing = Arc::clone(&tab.backing);
    tab.navigation
        .view_mut()
        .selection
        .set_range(&backing, 0, COUNT - 1);
    let _ = take_row_key_calls();
    let mut visited = 0usize;
    tab.visit_selected(|_| visited += 1);
    assert_eq!(visited, COUNT);
    assert_eq!(take_row_key_calls(), 0);

    // 4. Stale key (e.g. during StreamingPartial) resolves cleanly to empty with zero Row::key calls.
    tab.navigation
        .view_mut()
        .selection
        .set_single(RowKey::Local(dir_a.join("not-yet-loaded.txt")));
    let _ = take_row_key_calls();
    assert!(tab.selected().is_empty());
    assert_eq!(take_row_key_calls(), 0);

    // 5. Shift-selecting two adjacent rows and navigating to an empty directory compacts history
    //    and releases the 50,000-key SelectionBacking once active tab.backing is replaced.
    tab.navigation
        .view_mut()
        .selection
        .set_range(&backing, 100, 101);
    let weak_backing = Arc::downgrade(&backing);
    drop(backing);
    assert_eq!(Arc::strong_count(&tab.backing), 2);

    let open_empty = tab.navigation.prepare_open(
        Location::from(dir_b.as_path()),
        None,
        ReadOptions::default(),
    );
    assert_eq!(
        tab.navigation
            .finish_load(&open_empty, Ok(None))
            .expect("commit empty directory"),
        LoadOutcome::Applied
    );
    assert_eq!(
        Arc::strong_count(&tab.backing),
        1,
        "history visit must drop its Arc<SelectionBacking> on commit"
    );

    tab.rows.clear();
    tab.backing = SelectionBacking::from_items(std::iter::empty());
    assert!(
        weak_backing.upgrade().is_none(),
        "50,000-key SelectionBacking must be freed after navigating into an empty directory"
    );
    let previous = tab.navigation.history_view(0).expect("previous visit");
    assert!(!previous.selection.is_range());
    assert_eq!(
        previous.selection.as_slice(),
        &[
            RowKey::Local(dir_a.join("entry-00100.txt")),
            RowKey::Local(dir_a.join("entry-00101.txt")),
        ]
    );
}
