use std::{cell::Cell, path::PathBuf, rc::Rc};

use gds::service::remote::Address;
use zgui::prelude::{AnyView, GetUntracked as _};

use super::{
    devices::pending_removals_include,
    lifecycle::{Lifecycle, preview_slice},
    paste::DropTargetDisposition,
    remote::{classify_uri_payload, renamed_remote_address, server_affected_tab_ids},
};
use crate::{
    entities::location::{
        Location,
        places::Places,
        volumes::{DeviceAction, DeviceKind, Drive, Snapshot, Volume, VolumeId},
    },
    features::file_operations::{
        history,
        paste::{Inspection, PasteJob},
        transfer,
    },
    pages::workspace::{
        shell::chrome::tests::run_browser_harness,
        state::model::{FILES_TASK_KEY, Prompt, Tab},
    },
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
        "/tmp/plain".to_owned(),
    ]);
    assert_eq!(
        payload.local,
        vec![PathBuf::from("/tmp/demo.txt"), PathBuf::from("/tmp/plain")]
    );
    assert_eq!(payload.remote.len(), 1);
    assert_eq!(payload.remote[0].host(), "example.com");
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
                ctx.0.prompt.get_untracked(),
                Prompt::Conflict { .. }
            ));
            assert_eq!(ctx.queued_prompt_count(), 1);
            assert!(!cancelled_flag.get());

            // Cancelling the "files" task from the footer Tasks list dismisses the active
            // conflict, settles its lease, AND advances the FIFO queue to the queued prompt!
            assert!(ctx.cancel_background_task(FILES_TASK_KEY));
            assert!(cancelled_flag.get());
            assert!(!ctx.is_background_task_busy_untracked(FILES_TASK_KEY));
            assert!(matches!(ctx.0.prompt.get_untracked(), Prompt::About));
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
            assert!(matches!(ctx.0.prompt.get_untracked(), Prompt::About));
            assert_eq!(ctx.queued_prompt_count(), 1);

            assert!(ctx.cancel_conflict_prompt(queued_id));
            assert!(queued_cancelled.get());
            assert!(matches!(ctx.0.prompt.get_untracked(), Prompt::About));
            assert_eq!(ctx.queued_prompt_count(), 0);

            ctx.cancel_prompt();
            assert!(matches!(ctx.0.prompt.get_untracked(), Prompt::Closed));
        },
    );
}
