use std::{cell::Cell, path::PathBuf, rc::Rc};

use gds::service::remote::Address;
use zgui::prelude::{AnyView, GetUntracked as _, Set as _};
use zgui::reactive::prelude::IsDisposed as _;

use super::{
    devices::{DeviceOps, ensure_device_drain_observer, pending_removals_include},
    lifecycle::{Lifecycle, preview_slice},
    local::{CopyTarget, LocalOps, resolve_copy_target},
    paste::DropTargetDisposition,
    remote::{RemoteOps, classify_uri_payload, renamed_remote_address, server_affected_tab_ids},
};
use crate::{
    entities::{
        file::directory::{Entry, EntryDetails, EntryKind},
        location::{
            Location,
            places::Places,
            volumes::{DeviceAction, DeviceKind, Drive, Snapshot, Volume, VolumeId},
        },
    },
    features::file_operations::{
        history,
        paste::{Inspection, PasteJob},
        recycle, transfer,
    },
    pages::workspace::{
        navigation::Navigator,
        projection::Rows,
        shell::chrome::tests::run_browser_harness,
        state::{
            menus::Surface,
            model::{Contents, FILES_TASK_KEY, Prompt, Row, Tab, remote_task_key},
        },
    },
    shared::lib::selection::SelectionBacking,
};

fn sample_volume(attachment: &str, drive: &str) -> Volume {
    Volume {
        id: VolumeId {
            stable: Some(format!("uuid-{attachment}")),
            attachment: attachment.to_owned(),
        },
        object: format!("/org/freedesktop/UDisks2/block_devices/{attachment}"),
        drive: Some(drive.to_owned()),
        backing_encrypted: None,
        crypto_uuid: None,
        name: attachment.to_owned(),
        size: 1024,
        label: attachment.to_owned(),
        filesystem: "ext4".to_owned(),
        read_only: false,
        locked: false,
        mountable: true,
        system_mount: false,
        mount_points: vec![PathBuf::from(format!("/run/media/{attachment}"))],
        visible: true,
        hint_icon_name: None,
        hint_symbolic_icon_name: None,
    }
}

#[test]
fn classify_uri_payload_separates_local_and_remote_uris() {
    let payload = classify_uri_payload(&[
        "file:///tmp/demo.txt".to_owned(),
        "sftp://alice@example.com/srv/notes.md".to_owned(),
        "archive:///tmp/data.zip!docs/readme.txt".to_owned(),
        "/tmp/plain".to_owned(),
    ]);
    assert_eq!(
        payload.local,
        vec![PathBuf::from("/tmp/demo.txt"), PathBuf::from("/tmp/plain")]
    );
    assert_eq!(payload.remote.len(), 1);
    assert_eq!(payload.remote[0].host(), "example.com");
    assert_eq!(payload.archive.len(), 1);
    assert_eq!(
        payload.archive[0].archive_path(),
        PathBuf::from("/tmp/data.zip").as_path()
    );
    assert_eq!(payload.archive[0].inner().as_str(), "docs/readme.txt");
}

#[test]
fn renamed_remote_address_validates_and_replaces_leaf_preserving_host() {
    let addr =
        Address::parse("sftp://alice@example.com/srv/old.txt").expect("valid remote test address");
    let renamed = renamed_remote_address(&addr, "new.txt").expect("valid renamed target");
    assert_eq!(renamed.name(), "new.txt");
    assert_eq!(renamed.host(), "example.com");
    assert!(renamed_remote_address(&addr, "bad/name").is_err());
}

#[test]
fn server_affected_tab_ids_matches_all_tabs_sharing_disconnected_server() {
    let places = Places::default();
    let addr_a1 = Address::parse("sftp://alice@alpha.example/srv").expect("valid sftp a1");
    let addr_a2 = Address::parse("sftp://alice@alpha.example/var/log").expect("valid sftp a2");
    let addr_b = Address::parse("sftp://alice@beta.example/srv").expect("valid sftp b");
    let key_alpha = addr_a1.connection_key();

    let tabs = vec![
        Tab::new(10, Location::Remote(addr_a1), &places, false),
        Tab::new(
            20,
            Location::from(PathBuf::from("/tmp").as_path()),
            &places,
            false,
        ),
        Tab::new(30, Location::Remote(addr_b), &places, false),
        Tab::new(40, Location::Remote(addr_a2), &places, true),
    ];

    assert_eq!(server_affected_tab_ids(&tabs, &key_alpha), vec![10, 40]);
}

#[test]
fn pending_removals_marks_all_sibling_drive_volumes_busy_while_draining() {
    let drive_usb = Drive {
        id: "usb-drive-1".to_owned(),
        name: "USB Stick".to_owned(),
        kind: DeviceKind::Usb,
        can_power_off: true,
        can_eject: true,
        sibling_id: Some("usb-enclosure-1".to_owned()),
    };
    let drive_other = Drive {
        id: "nvme-drive-1".to_owned(),
        name: "Internal NVMe".to_owned(),
        kind: DeviceKind::Disk,
        can_power_off: false,
        can_eject: false,
        sibling_id: None,
    };
    let vol_usb_p1 = sample_volume("sdb1", "usb-drive-1");
    let vol_usb_p2 = sample_volume("sdb2", "usb-drive-1");
    let vol_nvme = sample_volume("nvme0n1p2", "nvme-drive-1");

    let snapshot = Snapshot {
        drives: vec![drive_usb, drive_other],
        volumes: vec![vol_usb_p1.clone(), vol_usb_p2.clone(), vol_nvme.clone()],
    };
    let pending = vec![DeviceAction::Unmount(vol_usb_p1.id.clone())];

    assert!(pending_removals_include(
        &snapshot,
        &pending,
        &vol_usb_p1.id
    ));
    assert!(pending_removals_include(
        &snapshot,
        &pending,
        &vol_usb_p2.id
    ));
    assert!(!pending_removals_include(&snapshot, &pending, &vol_nvme.id));
}

#[test]
fn preview_slice_caps_preview_at_five_items_and_reports_overflow() {
    let names = vec![
        "one".to_owned(),
        "two".to_owned(),
        "three".to_owned(),
        "four".to_owned(),
        "five".to_owned(),
        "six".to_owned(),
        "seven".to_owned(),
    ];
    let (items, overflow) = preview_slice(names);
    assert_eq!(items.len(), 5);
    assert_eq!(items[4], "five");
    assert_eq!(overflow, 2);
}

#[test]
fn drop_target_disposition_classifies_lexically_and_canonically() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    let other = temp.path().join("other");
    let folder_a = home.join("FolderA");
    let folder_sub = folder_a.join("Sub");
    let note = home.join("note.txt");
    std::fs::create_dir_all(&folder_sub).expect("create FolderA/Sub");
    std::fs::create_dir_all(&other).expect("create other");
    std::fs::write(&note, b"hi").expect("create note.txt");

    // Moving a file or folder into its own parent folder is a silent no-op; explicit Copy proceeds.
    assert_eq!(
        DropTargetDisposition::classify(std::slice::from_ref(&note), &home, false),
        DropTargetDisposition::SilentNoop
    );
    assert_eq!(
        DropTargetDisposition::classify(&[note.clone(), folder_a.clone()], &home, false),
        DropTargetDisposition::SilentNoop
    );
    assert_eq!(
        DropTargetDisposition::classify(std::slice::from_ref(&note), &home, true),
        DropTargetDisposition::Transfer
    );

    // Dropping a folder onto itself (Move or Copy) is a silent no-op.
    assert_eq!(
        DropTargetDisposition::classify(std::slice::from_ref(&folder_a), &folder_a, false),
        DropTargetDisposition::SilentNoop
    );
    assert_eq!(
        DropTargetDisposition::classify(std::slice::from_ref(&folder_a), &folder_a, true),
        DropTargetDisposition::SilentNoop
    );
    assert_eq!(
        DropTargetDisposition::classify(&[note.clone(), folder_a.clone()], &folder_a, false),
        DropTargetDisposition::SilentNoop
    );

    // Dropping a folder into a strict descendant subfolder remains an invalid IntoDescendant drop.
    assert_eq!(
        DropTargetDisposition::classify(std::slice::from_ref(&folder_a), &folder_sub, false),
        DropTargetDisposition::IntoDescendant
    );
    assert_eq!(
        DropTargetDisposition::classify(&[note.clone(), folder_a.clone()], &folder_sub, true),
        DropTargetDisposition::IntoDescendant
    );

    // Dropping into an unrelated directory proceeds normally.
    assert_eq!(
        DropTargetDisposition::classify(&[note.clone(), folder_a.clone()], &other, false),
        DropTargetDisposition::Transfer
    );

    // Symlink aliases stay lexical on the UI thread (`classify`) and resolve canonically off-thread
    // (`classify_canonical`).
    #[cfg(unix)]
    {
        let home_link = temp.path().join("home-link");
        let sub_link = temp.path().join("sub-link");
        std::os::unix::fs::symlink(&home, &home_link).expect("symlink home");
        std::os::unix::fs::symlink(&folder_sub, &sub_link).expect("symlink sub");
        assert_eq!(
            DropTargetDisposition::classify(std::slice::from_ref(&note), &home_link, false),
            DropTargetDisposition::Transfer
        );
        assert_eq!(
            DropTargetDisposition::classify_canonical(
                std::slice::from_ref(&note),
                &home_link,
                false
            ),
            DropTargetDisposition::SilentNoop
        );
        assert_eq!(
            DropTargetDisposition::classify_canonical(
                std::slice::from_ref(&folder_a),
                &sub_link,
                false
            ),
            DropTargetDisposition::IntoDescendant
        );
    }
}

#[test]
fn history_menu_reads_directly_from_single_source_history_stack() {
    let temp = tempfile::tempdir().expect("tempdir");
    let src = temp.path().join("src");
    let dst = temp.path().join("dst");
    std::fs::create_dir_all(&src).expect("create src");
    std::fs::create_dir_all(&dst).expect("create dst");
    let demo = src.join("demo.txt");
    std::fs::write(&demo, b"hello").expect("write demo");
    let report = transfer::Batch::new(transfer::Request {
        paths: vec![demo],
        destination: dst,
        mode: transfer::Mode::Copy,
    })
    .expect("copy batch")
    .execute();
    let steps = history::transfer_steps(&report);
    assert_eq!(steps.len(), 1);

    run_browser_harness(
        temp.path(),
        (800.0, 600.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |_harness, browser| {
            let ctx = browser.context();
            let lifecycle = Lifecycle(ctx);
            assert!(!lifecycle.history_available(false));

            // Even a direct write into `state.history` (without any side-channel preview cache)
            // is immediately reflected in `history_available` and `history_label`.
            ctx.update(|state| {
                state
                    .history
                    .record(history::Entry::new(history::Kind::Copy, steps.clone()));
            });
            assert!(lifecycle.history_available(false));
            let undo_label = lifecycle.history_label(false);
            assert!(
                undo_label.contains("Copy") || undo_label.contains("复制"),
                "expected Copy undo label, got: {undo_label}"
            );

            lifecycle.clear_history();
            assert!(!lifecycle.history_available(false));
        },
    );
}

#[test]
fn fifo_prompt_queue_preserves_active_conflict_and_footer_cancel_settles_and_advances() {
    let temp = tempfile::tempdir().expect("tempdir");
    let src = temp.path().join("src");
    let dst = temp.path().join("dst");
    std::fs::create_dir_all(&src).expect("create src");
    std::fs::create_dir_all(&dst).expect("create dst");
    std::fs::write(src.join("a.txt"), b"new").expect("write src");
    std::fs::write(dst.join("a.txt"), b"old").expect("write dst");

    let job = PasteJob::new(dst, transfer::Mode::Copy, vec![src.join("a.txt")]);
    let Inspection::Conflict { conflict, .. } = job.inspect() else {
        panic!("expected conflict");
    };

    run_browser_harness(
        temp.path(),
        (800.0, 600.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |_harness, browser| {
            let ctx = browser.context();
            let lease = Lifecycle(ctx)
                .acquire_operation("Pasting files")
                .expect("acquire files lease");
            let lease_slot = Rc::new(std::cell::RefCell::new(Some(lease)));
            let cancelled_flag = Rc::new(Cell::new(false));
            let cancelled_for_cb = Rc::clone(&cancelled_flag);
            let lease_for_cb = Rc::clone(&lease_slot);

            let conflict_id = ctx.conflict_prompt(
                transfer::Mode::Copy,
                conflict.clone(),
                |_| {},
                move || {
                    cancelled_for_cb.set(true);
                    if let Some(lease) = lease_for_cb.borrow_mut().take() {
                        lease.finish();
                    }
                },
            );
            let cancel_weak = ctx.downgrade();
            ctx.set_background_task_on_cancel(
                FILES_TASK_KEY,
                Some(Rc::new(move || {
                    if let Some(ctx) = cancel_weak.upgrade() {
                        let _ = ctx.cancel_conflict_prompt(conflict_id);
                    }
                })),
            );

            // Opening another prompt while Conflict is active MUST queue it FIFO instead of
            // overwriting and stranding the active paste!
            ctx.open_prompt(Prompt::About);
            assert!(matches!(
                ctx.prompts().active().get_untracked(),
                Prompt::Conflict { .. }
            ));
            assert_eq!(ctx.queued_prompt_count(), 1);
            assert!(!cancelled_flag.get());

            // Cancelling the "files" task from the footer Tasks list dismisses the active
            // conflict, settles its lease, AND advances the FIFO queue to the queued prompt!
            assert!(ctx.cancel_background_task(FILES_TASK_KEY));
            assert!(cancelled_flag.get());
            assert!(!ctx.is_background_task_busy_untracked(FILES_TASK_KEY));
            assert!(matches!(
                ctx.prompts().active().get_untracked(),
                Prompt::About
            ));
            assert_eq!(ctx.queued_prompt_count(), 0);

            // A conflict prompt queued behind an active prompt can also be cancelled directly
            // without disturbing the currently open prompt.
            let queued_cancelled = Rc::new(Cell::new(false));
            let queued_flag = Rc::clone(&queued_cancelled);
            let queued_id = ctx.conflict_prompt(
                transfer::Mode::Copy,
                conflict,
                |_| {},
                move || {
                    queued_flag.set(true);
                },
            );
            assert!(matches!(
                ctx.prompts().active().get_untracked(),
                Prompt::About
            ));
            assert_eq!(ctx.queued_prompt_count(), 1);

            assert!(ctx.cancel_conflict_prompt(queued_id));
            assert!(queued_cancelled.get());
            assert!(matches!(
                ctx.prompts().active().get_untracked(),
                Prompt::About
            ));
            assert_eq!(ctx.queued_prompt_count(), 0);

            ctx.cancel_prompt();
            assert!(matches!(
                ctx.prompts().active().get_untracked(),
                Prompt::Closed
            ));
        },
    );
}

#[test]
fn drain_device_removals_short_circuits_without_bumping_revision_when_tasks_busy() {
    let temp = tempfile::tempdir().expect("tempdir");
    let volume = sample_volume("sdb1", "usb-drive-1");

    run_browser_harness(
        temp.path(),
        (800.0, 600.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |harness, browser| {
            let ctx = browser.context();
            let lease = Lifecycle(ctx)
                .acquire_operation("Copying files")
                .expect("acquire files lease");
            ctx.update(|state| {
                state
                    .pending_device_removals
                    .push(DeviceAction::Unmount(volume.id.clone()));
            });
            ensure_device_drain_observer(ctx);
            harness.settle(4);

            let rev_before = ctx.0.revision.get_untracked();
            DeviceOps(ctx).drain_device_removals();
            harness.settle(8);

            assert_eq!(ctx.0.revision.get_untracked(), rev_before);
            assert_eq!(
                ctx.read_untracked(|state| state.pending_device_removals.len()),
                1
            );

            // Clear pending removal before releasing lease so teardown does not invoke UDisks.
            ctx.update(|state| state.pending_device_removals.clear());
            lease.finish();
        },
    );
}

#[test]
fn closing_remote_tab_detaches_running_task_and_blocks_server_disconnect_until_finished() {
    let temp = tempfile::tempdir().expect("tempdir");
    let addr = Address::parse("sftp://alice@alpha.example/srv").expect("valid remote address");
    let conn_key = addr.connection_key();

    run_browser_harness(
        temp.path(),
        (800.0, 600.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |_harness, browser| {
            let ctx = browser.context();
            let (remote_tab_id, remote_tab_index) = ctx.update(|state| {
                let id = state.next_tab;
                state.next_tab += 1;
                let tab = Tab::new(id, Location::Remote(addr.clone()), &state.places, false);
                state.tabs.push(tab);
                (id, state.tabs.len() - 1)
            });
            let task_key = remote_task_key(remote_tab_id);
            let lease = ctx
                .acquire_cancellable_task(task_key.clone(), "Transferring 1 item")
                .expect("acquire remote task lease");
            lease.bind_remote_connections(vec![conn_key.clone()]);

            // Closing the remote tab leaves the running transfer detached in the footer.
            Navigator(ctx).close_tab(remote_tab_index);
            assert!(ctx.read_untracked(|state| state.tabs.iter().all(|t| t.id != remote_tab_id)));
            assert!(ctx.is_background_task_busy_untracked(&task_key));
            assert!(ctx.has_background_task_for_connection_untracked(&conn_key));

            // Disconnecting the server is blocked while the detached transfer is still active.
            ctx.chrome().notice.set(None);
            RemoteOps(ctx).disconnect_remote_address(addr.clone());
            assert!(ctx.chrome().notice.get_untracked().is_some());

            // Cancelling from the footer triggers the detached task's token, and finishing its
            // lease clears both the footer entry and the server connection guard.
            assert!(ctx.cancel_background_task(&task_key));
            assert!(lease.is_cancelled());
            lease.finish();
            assert!(!ctx.is_background_task_busy_untracked(&task_key));
            assert!(!ctx.has_background_task_for_connection_untracked(&conn_key));
        },
    );
}

#[test]
fn cancel_all_background_tasks_runs_hooks_outside_signal_borrow() {
    let temp = tempfile::tempdir().expect("tempdir");

    run_browser_harness(
        temp.path(),
        (800.0, 600.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |_harness, browser| {
            let ctx = browser.context();
            let lease = Lifecycle(ctx)
                .acquire_operation("Pasting files")
                .expect("acquire files lease");
            let hook_ran = Rc::new(Cell::new(false));
            let hook_flag = Rc::clone(&hook_ran);
            let weak = ctx.downgrade();
            lease.set_on_cancel(Some(Rc::new(move || {
                hook_flag.set(true);
                // Re-entering `background_tasks` inside an `on_cancel` hook must not panic.
                if let Some(ctx) = weak.upgrade() {
                    ctx.set_background_task_detail(FILES_TASK_KEY, Some("cancelling".to_owned()));
                }
            })));

            ctx.cancel_all_background_tasks();
            assert!(hook_ran.get());
            assert!(lease.is_cancelled());
            lease.finish();
        },
    );
}

#[test]
fn menus_close_and_set_surface_dispose_columns_signals() {
    let temp = tempfile::tempdir().expect("tempdir");

    run_browser_harness(
        temp.path(),
        (800.0, 600.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |_harness, browser| {
            let ctx = browser.context();
            ctx.0
                .state
                .borrow_mut()
                .tab_mut()
                .navigation
                .cancel_pending();
            let rows = Rows(ctx);

            rows.configure_columns();
            let Surface::Columns {
                layout: layout_1,
                scope: scope_1,
                ..
            } = ctx.services().menus.surface.get_untracked()
            else {
                panic!("expected Surface::Columns after configure_columns");
            };
            assert!(!layout_1.is_disposed());
            assert!(!scope_1.is_disposed());

            // Replacing an open Columns surface disposes the outgoing signals.
            rows.configure_columns();
            assert!(layout_1.is_disposed());
            assert!(scope_1.is_disposed());

            let Surface::Columns {
                layout: layout_2,
                scope: scope_2,
                ..
            } = ctx.services().menus.surface.get_untracked()
            else {
                panic!("expected replacement Surface::Columns");
            };
            assert!(!layout_2.is_disposed());
            assert!(!scope_2.is_disposed());

            // Closing the menu disposes the active Columns signals.
            ctx.services().menus.close();
            assert!(layout_2.is_disposed());
            assert!(scope_2.is_disposed());
        },
    );
}

#[test]
fn copy_in_trash_ignores_selected_trash_rows_and_does_not_stage_live_path() {
    let temp = tempfile::tempdir().expect("tempdir");
    let live_path = temp.path().join("recreated.txt");
    std::fs::write(&live_path, b"live content").expect("write recreated live file");

    let places = Places::default();
    let trash_entry = recycle::Entry::test_fixture("trash-copy-guard", live_path.clone());
    let trash_row = Row::Trash(trash_entry.clone());
    let trash_key = trash_row.key();

    // Pure resolution excludes Contents::Trash and Row::Trash even when original_path exists on disk.
    let mut trash_tab = Tab::new(1, Location::Trash, &places, false);
    trash_tab.contents = Contents::Trash(vec![trash_entry.clone()]);
    trash_tab.rows = vec![trash_row.clone()];
    trash_tab.backing = SelectionBacking::from_items([trash_key.clone()]);
    trash_tab
        .navigation
        .view_mut()
        .selection
        .set_single(trash_key.clone());
    assert_eq!(resolve_copy_target(&trash_tab), CopyTarget::Empty);

    // Non-file rows (e.g. Places) also resolve cleanly to Empty instead of failing in Batch::new.
    let place_row = Row::Place(Location::from(temp.path()));
    let place_key = place_row.key();
    let mut places_tab = Tab::new(2, Location::Favorites, &places, false);
    places_tab.contents = Contents::Places(vec![Location::from(temp.path())]);
    places_tab.rows = vec![place_row];
    places_tab.backing = SelectionBacking::from_items([place_key.clone()]);
    places_tab
        .navigation
        .view_mut()
        .selection
        .set_single(place_key);
    assert_eq!(resolve_copy_target(&places_tab), CopyTarget::Empty);

    // Regular live file rows still resolve to their live local path.
    let file_row = Row::File(Entry::new(
        live_path.clone(),
        "recreated.txt".into(),
        EntryKind::File,
        Some(12),
        None,
        EntryDetails::default(),
    ));
    let file_key = file_row.key();
    let mut dir_tab = Tab::new(3, Location::from(temp.path()), &places, false);
    dir_tab.rows = vec![file_row];
    dir_tab.backing = SelectionBacking::from_items([file_key.clone()]);
    dir_tab.navigation.view_mut().selection.set_single(file_key);
    assert_eq!(
        resolve_copy_target(&dir_tab),
        CopyTarget::Local(vec![live_path.clone()])
    );

    // End-to-end LocalOps::copy(false / true) on a Trash tab raises no error notice and leaves
    // the live file at `original_path` unstaged.
    run_browser_harness(
        temp.path(),
        (800.0, 600.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |harness, browser| {
            let ctx = browser.context();
            ctx.update(|state| {
                let tab = state.tab_mut();
                tab.navigation.cancel_pending();
                tab.contents = Contents::Trash(vec![trash_entry.clone()]);
                tab.rows = vec![trash_row.clone()];
                tab.backing = SelectionBacking::from_items([trash_key.clone()]);
                tab.navigation
                    .view_mut()
                    .selection
                    .set_single(trash_key.clone());
            });
            ctx.chrome().notice.set(None);

            LocalOps(ctx).copy(false);
            LocalOps(ctx).copy(true);
            harness.settle(4);

            assert!(ctx.chrome().notice.get_untracked().is_none());
            assert!(ctx.services().clipboard.snapshot_untracked().is_none());
        },
    );
}

#[test]
fn select_context_updates_selection_without_bumping_structural_revision() {
    let temp = tempfile::tempdir().expect("tempdir");
    let file_a = temp.path().join("alpha.txt");
    let file_b = temp.path().join("beta.txt");
    std::fs::write(&file_a, b"a").expect("write alpha");
    std::fs::write(&file_b, b"b").expect("write beta");

    run_browser_harness(
        temp.path(),
        (800.0, 600.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |_harness, browser| {
            let ctx = browser.context();
            let row_a = Row::File(Entry::new(
                file_a,
                "alpha.txt".into(),
                EntryKind::File,
                Some(1),
                None,
                EntryDetails::default(),
            ));
            let row_b = Row::File(Entry::new(
                file_b,
                "beta.txt".into(),
                EntryKind::File,
                Some(1),
                None,
                EntryDetails::default(),
            ));
            let key_a = row_a.key();
            let key_b = row_b.key();
            ctx.update(|state| {
                let tab = state.tab_mut();
                tab.navigation.cancel_pending();
                tab.rows = vec![row_a, row_b];
                tab.backing = SelectionBacking::from_items([key_a, key_b.clone()]);
                tab.navigation.view_mut().selection.clear();
                tab.navigation.view_mut().cursor = None;
            });

            let rev_before = ctx.0.revision.get_untracked();
            let sel_before = ctx.0.selection.get_untracked();

            LocalOps(ctx).select_context(1);

            assert_eq!(ctx.0.revision.get_untracked(), rev_before);
            assert_eq!(ctx.0.selection.get_untracked(), sel_before + 1);
            ctx.read_untracked(|state| {
                let view = state.tab().navigation.view();
                assert!(view.selection.contains(&key_b));
                assert_eq!(view.cursor.as_ref(), Some(&key_b));
            });

            // Re-selecting the already-focused row is a complete no-op.
            let sel_after = ctx.0.selection.get_untracked();
            LocalOps(ctx).select_context(1);
            assert_eq!(ctx.0.revision.get_untracked(), rev_before);
            assert_eq!(ctx.0.selection.get_untracked(), sel_after);
        },
    );
}

#[test]
fn atomic_and_cancellable_leases_drive_files_busy_state_and_release_on_drop() {
    let temp = tempfile::tempdir().expect("tempdir");

    run_browser_harness(
        temp.path(),
        (800.0, 600.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |_harness, browser| {
            let ctx = browser.context();
            let lifecycle = Lifecycle(ctx);
            assert!(!ctx.is_files_task_busy_untracked());

            // Atomic lease marks files busy, blocks concurrent acquisition, and refuses cancel.
            let atomic = lifecycle
                .acquire_atomic_operation("Applying permissions")
                .expect("acquire atomic lease");
            assert!(ctx.is_files_task_busy_untracked());
            assert!(lifecycle.acquire_operation("Concurrent paste").is_none());
            assert!(!ctx.cancel_background_task(FILES_TASK_KEY));
            drop(atomic);
            assert!(!ctx.is_files_task_busy_untracked());

            // Cancellable lease provides a live token directly without Option unwrapping.
            let cancellable = lifecycle
                .acquire_operation("Copying files")
                .expect("acquire cancellable lease");
            let token = cancellable.token();
            assert!(!token.is_cancelled());
            assert!(ctx.is_files_task_busy_untracked());
            assert!(ctx.cancel_background_task(FILES_TASK_KEY));
            assert!(token.is_cancelled());
            assert!(cancellable.is_cancelled());
            cancellable.finish();
            assert!(!ctx.is_files_task_busy_untracked());
        },
    );
}

#[test]
fn remote_cut_populates_uri_clipboard_footer_status_and_cancels_on_escape() {
    let temp = tempfile::tempdir().expect("tempdir");

    run_browser_harness(
        temp.path(),
        (800.0, 600.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |harness, browser| {
            let ctx = browser.context();
            let remote_addr =
                Address::parse("sftp://alice@example.com/srv/remote-doc.txt").expect("remote addr");
            let remote_uri = remote_addr.to_string();
            let clipboard = ctx.services().clipboard.clone();
            let uri_for_write = remote_uri.clone();
            let done = Rc::new(Cell::new(false));
            let done_flag = Rc::clone(&done);
            ctx.services().owner.with(|| {
                drop(zgui::reactive::spawn_local(async move {
                    clipboard
                        .write_uris(
                            crate::shared::lib::clipboard::Mode::Cut,
                            vec![uri_for_write],
                        )
                        .await
                        .expect("write remote cut uri");
                    done_flag.set(true);
                }));
            });
            for _ in 0..32 {
                harness.pump();
                let _ = zgui::reactive::flush();
                if done.get() {
                    break;
                }
            }
            assert!(done.get(), "write_uris local task must complete");

            let snap = ctx
                .services()
                .clipboard
                .uri_snapshot_untracked()
                .expect("remote cut snapshot");
            assert_eq!(snap.mode, crate::shared::lib::clipboard::Mode::Cut);
            assert_eq!(snap.uris, vec![remote_uri.clone()]);
            assert!(snap.can_cancel());

            let summary = ctx.services().owner.with(|| {
                zgui::prelude::Signal::derive_local({
                    let ctx = ctx.clone();
                    move || {
                        crate::pages::workspace::panes::status::StatusBar(&ctx)
                            .status_summary(crate::pages::workspace::panes::status::Kind::Clipboard)
                    }
                })
                .get_untracked()
            });
            assert_eq!(summary.icon, gds::ui::IconName::Scissors);
            assert_eq!(summary.count, 1);
            assert_eq!(summary.label, "remote-doc.txt");

            assert!(Lifecycle(ctx).cancel_clipboard_cut());
            for _ in 0..32 {
                harness.pump();
                let _ = zgui::reactive::flush();
                if ctx.services().clipboard.uri_snapshot_untracked().is_none() {
                    break;
                }
            }

            assert!(ctx.services().clipboard.uri_snapshot_untracked().is_none());
            let cleared = ctx.services().owner.with(|| {
                zgui::prelude::Signal::derive_local({
                    let ctx = ctx.clone();
                    move || {
                        crate::pages::workspace::panes::status::StatusBar(&ctx)
                            .status_summary(crate::pages::workspace::panes::status::Kind::Clipboard)
                    }
                })
                .get_untracked()
            });
            assert_eq!(cleared.count, 0);
        },
    );
}
