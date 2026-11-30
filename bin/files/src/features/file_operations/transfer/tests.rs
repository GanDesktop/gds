use super::{
    Batch, CollisionPolicy, CommitDisposition, CommittedDestination, DEFAULT_COPY_BUFFER_SIZE,
    Error, Item, Mode, Node, PlannedEntry, Prepared, PreviewSession, Snapshot, TransferOutcome,
    remove_empty_dir_if_empty,
};
use std::{ffi::OsString, fs, path::PathBuf};
use tokio_util::sync::CancellationToken;

// These races must occur between the copy and source cleanup. A UI scenario
// cannot reliably stop an external writer at that boundary.
struct CopiedTree {
    root: tempfile::TempDir,
    source: PathBuf,
    destination: PathBuf,
    prepared: Prepared,
    copied: super::Copied,
}

impl CopiedTree {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("isolated transfer");
        let source = root.path().join("source");
        let destination = root.path().join("destination");
        fs::create_dir(&source).expect("source directory");
        fs::write(source.join("copied"), b"original").expect("source payload");
        let prepared = Prepared::new(&Item {
            source: source.clone(),
            destination: destination.clone(),
            policy: CollisionPolicy::Fail,
            outcome: TransferOutcome::Failed(Error::Cancelled),
        })
        .expect("prepare copy");
        let copied = Node {
            cancel: CancellationToken::new(),
            source: source.clone(),
            destination: destination.clone(),
            buffer_size: DEFAULT_COPY_BUFFER_SIZE,
        }
        .copy_root()
        .expect("copy before concurrent write");
        Self {
            root,
            source,
            destination,
            prepared,
            copied,
        }
    }

    fn assert_preserved(self, changed: &str) {
        assert!(self.prepared.remove_source(&self.copied).is_err());
        assert_eq!(
            fs::read(self.source.join(changed)).expect("concurrent data survives"),
            b"concurrent data"
        );
        assert_eq!(
            fs::read(self.destination.join("copied")).expect("committed copy survives"),
            b"original"
        );
        assert!(!self.destination.join("new").exists());
    }
}

#[test]
fn cross_device_cleanup_preserves_concurrent_additions() {
    let copied = CopiedTree::new();
    fs::write(copied.source.join("new"), b"concurrent data").expect("concurrent addition");
    copied.assert_preserved("new");
}

#[test]
fn cross_device_cleanup_preserves_concurrent_edits() {
    let copied = CopiedTree::new();
    fs::write(copied.source.join("copied"), b"concurrent data").expect("concurrent edit");
    copied.assert_preserved("copied");
}

#[test]
fn cross_device_cleanup_preserves_replaced_inodes() {
    let copied = CopiedTree::new();
    fs::rename(
        copied.source.join("copied"),
        copied.root.path().join("old-inode"),
    )
    .expect("retain original inode");
    fs::write(copied.source.join("copied"), b"concurrent data").expect("concurrent replacement");
    copied.assert_preserved("copied");
}

#[test]
fn copies_file_and_directory_tags_before_restoring_readonly_permissions() {
    use gds::service::file_tags;
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("isolated tempdir for tag transfer test");
    let source = root.path().join("source");
    let destination = root.path().join("copy");
    fs::create_dir(&source).expect("create source directory");
    fs::write(source.join("file"), "payload").expect("write source file");
    file_tags::write(&source, &["工作".into()]).expect("tag source directory");
    file_tags::write(&source.join("file"), &["Project/design".into()]).expect("tag source file");
    fs::set_permissions(source.join("file"), fs::Permissions::from_mode(0o444))
        .expect("set readonly file mode");
    fs::set_permissions(&source, fs::Permissions::from_mode(0o555))
        .expect("set readonly directory mode");
    let result = Node {
        source: source.clone(),
        destination: destination.clone(),
        cancel: CancellationToken::new(),
        buffer_size: DEFAULT_COPY_BUFFER_SIZE,
    }
    .copy_root();
    // Make the fixture removable even if an assertion fails.
    fs::set_permissions(&source, fs::Permissions::from_mode(0o755))
        .expect("restore writable source directory mode for cleanup");
    let copied_mode = fs::metadata(&destination)
        .expect("inspect copied directory")
        .permissions()
        .mode()
        & 0o777;
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o755))
        .expect("restore writable destination directory mode for cleanup");
    result.expect("copy readonly tree with tags");
    assert_eq!(copied_mode, 0o555);
    assert_eq!(
        file_tags::read(&destination).expect("read copied directory tags"),
        ["工作"]
    );
    assert_eq!(
        file_tags::read(&destination.join("file")).expect("read copied file tags"),
        ["Project/design"]
    );
    assert_eq!(
        fs::metadata(destination.join("file"))
            .expect("inspect copied file")
            .permissions()
            .mode()
            & 0o777,
        0o444
    );
}

#[test]
fn cross_device_cleanup_preserves_tags_changed_after_copy() {
    let copied = CopiedTree::new();
    gds::service::file_tags::write(&copied.source.join("copied"), &["external".into()])
        .expect("modify source file tags after copy");
    assert!(copied.prepared.remove_source(&copied.copied).is_err());
    assert_eq!(
        gds::service::file_tags::read(&copied.source.join("copied"))
            .expect("read preserved source file tags"),
        ["external"]
    );
}

#[test]
fn preserves_modified_timestamps_on_files_links_and_directories() {
    use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, UTIME_OMIT, utimensat};
    use std::os::unix::fs::{MetadataExt, symlink};

    let set_mtime = |path: &std::path::Path, secs: i64, nsecs: i64| {
        let stamps = Timestamps {
            last_access: Timespec {
                tv_sec: 0,
                tv_nsec: UTIME_OMIT,
            },
            last_modification: Timespec {
                tv_sec: secs as _,
                tv_nsec: nsecs as _,
            },
        };
        utimensat(CWD, path, &stamps, AtFlags::SYMLINK_NOFOLLOW).expect("set fixture mtime");
    };

    let root = tempfile::tempdir().expect("isolated tempdir for mtime transfer test");
    let source = root.path().join("source");
    let destination = root.path().join("destination");
    fs::create_dir(&source).expect("create source directory");
    fs::write(source.join("note.txt"), b"archived").expect("write source file");
    symlink("missing-target", source.join("dangling-link")).expect("create source symlink");

    set_mtime(&source.join("note.txt"), 946_684_800, 123_456_789);
    set_mtime(&source.join("dangling-link"), 978_307_200, 987_654_321);
    set_mtime(&source, 915_148_800, 555_000_111);

    let prepared = Prepared::new(&Item {
        source: source.clone(),
        destination: destination.clone(),
        policy: CollisionPolicy::Fail,
        outcome: TransferOutcome::Failed(Error::Cancelled),
    })
    .expect("prepare cross-device move fixture");
    let copied = Node {
        cancel: CancellationToken::new(),
        source: source.clone(),
        destination: destination.clone(),
        buffer_size: DEFAULT_COPY_BUFFER_SIZE,
    }
    .copy_root()
    .expect("copy source tree");
    prepared
        .remove_source(&copied)
        .expect("remove copied source tree");

    assert!(!source.exists());
    let file_meta = fs::symlink_metadata(destination.join("note.txt")).expect("copied file meta");
    assert_eq!(file_meta.mtime(), 946_684_800);
    assert_eq!(file_meta.mtime_nsec(), 123_456_789);

    let link_meta =
        fs::symlink_metadata(destination.join("dangling-link")).expect("copied symlink meta");
    assert_eq!(link_meta.mtime(), 978_307_200);
    assert_eq!(link_meta.mtime_nsec(), 987_654_321);

    let dir_meta = fs::symlink_metadata(&destination).expect("copied directory meta");
    assert_eq!(dir_meta.mtime(), 915_148_800);
    assert_eq!(dir_meta.mtime_nsec(), 555_000_111);
}

#[test]
fn replace_non_directory_atomically_overwrites_file_and_refuses_directories_or_self() {
    let root = tempfile::tempdir().expect("isolated tempdir");
    let src_dir = root.path().join("src");
    let dst_dir = root.path().join("dst");
    fs::create_dir_all(&src_dir).expect("create src");
    fs::create_dir_all(&dst_dir).expect("create dst");

    let src_file = src_dir.join("report.txt");
    let dst_file = dst_dir.join("report.txt");
    fs::write(&src_file, b"new-content").expect("write src");
    fs::write(&dst_file, b"old-content").expect("write dst");
    let expected = Snapshot::capture(&dst_file).expect("capture expected snapshot");

    // 1. Atomic Copy replace overwrites file when snapshot matches and marks Replaced.
    let report = Batch::planned(
        Mode::Copy,
        vec![PlannedEntry {
            source: src_file.clone(),
            destination_dir: dst_dir.clone(),
            target_name: OsString::from("report.txt"),
            policy: CollisionPolicy::ReplaceNonDirectory { expected },
        }],
    )
    .expect("planned batch")
    .execute();
    assert!(matches!(
        report.items[0].outcome,
        TransferOutcome::Completed(CommittedDestination {
            disposition: CommitDisposition::Replaced,
            ..
        })
    ));
    assert!(report.items[0].outcome.was_replaced());
    assert_eq!(fs::read(&dst_file).expect("read replaced"), b"new-content");
    assert_eq!(fs::read(&src_file).expect("source kept"), b"new-content");

    // 2. Replacing an existing directory with a file is refused without deleting the directory.
    let existing_subdir = dst_dir.join("folder");
    fs::create_dir_all(&existing_subdir).expect("create existing dir");
    fs::write(existing_subdir.join("keep.txt"), b"important").expect("write keep");
    let dir_snapshot = Snapshot::capture(&existing_subdir).expect("capture dir snapshot");
    let mismatch_report = Batch::planned(
        Mode::Copy,
        vec![PlannedEntry {
            source: src_file.clone(),
            destination_dir: dst_dir.clone(),
            target_name: OsString::from("folder"),
            policy: CollisionPolicy::ReplaceNonDirectory {
                expected: dir_snapshot,
            },
        }],
    )
    .expect("mismatch batch")
    .execute();
    assert!(matches!(
        mismatch_report.items[0].outcome,
        TransferOutcome::Failed(Error::Conflict { .. })
    ));
    assert_eq!(
        fs::read(existing_subdir.join("keep.txt")).expect("dir preserved"),
        b"important"
    );

    // 3. Replacing a file with itself is refused.
    let self_snapshot = Snapshot::capture(&src_file).expect("capture self snapshot");
    let self_report = Batch::planned(
        Mode::Copy,
        vec![PlannedEntry {
            source: src_file.clone(),
            destination_dir: src_dir.clone(),
            target_name: OsString::from("report.txt"),
            policy: CollisionPolicy::ReplaceNonDirectory {
                expected: self_snapshot,
            },
        }],
    )
    .expect("self batch")
    .execute();
    assert!(matches!(
        self_report.items[0].outcome,
        TransferOutcome::Failed(Error::Conflict { .. })
    ));
    assert_eq!(fs::read(&src_file).expect("self untouched"), b"new-content");

    // 4. remove_empty_dir_if_empty preserves non-empty dirs and removes empty dirs.
    let nonempty = root.path().join("nonempty");
    let empty = root.path().join("empty");
    fs::create_dir_all(&nonempty).expect("create nonempty");
    fs::write(nonempty.join("leftover"), b"stay").expect("write leftover");
    fs::create_dir_all(&empty).expect("create empty");
    assert!(!remove_empty_dir_if_empty(&nonempty).expect("check nonempty"));
    assert!(nonempty.exists());
    assert!(remove_empty_dir_if_empty(&empty).expect("remove empty"));
    assert!(!empty.exists());
}

#[test]
fn replace_refuses_concurrently_modified_or_retagged_destination_and_handles_vanished_target() {
    let root = tempfile::tempdir().expect("isolated tempdir");
    let src_dir = root.path().join("src");
    let dst_dir = root.path().join("dst");
    fs::create_dir_all(&src_dir).expect("create src");
    fs::create_dir_all(&dst_dir).expect("create dst");

    let src_file = src_dir.join("doc.txt");
    let dst_file = dst_dir.join("doc.txt");
    fs::write(&src_file, b"incoming-data").expect("write src");
    fs::write(&dst_file, b"original-data").expect("write dst");
    let approved = Snapshot::capture(&dst_file).expect("capture approved snapshot");

    // 1. Concurrent content edit changes size/ctime -> Move+Replace refuses without overwriting
    //    and restores the source file cleanly.
    fs::write(&dst_file, b"modified-after-approval").expect("concurrent edit");
    let edited_report = Batch::planned(
        Mode::Move,
        vec![PlannedEntry {
            source: src_file.clone(),
            destination_dir: dst_dir.clone(),
            target_name: OsString::from("doc.txt"),
            policy: CollisionPolicy::ReplaceNonDirectory { expected: approved },
        }],
    )
    .expect("edited batch")
    .execute();
    assert!(matches!(
        edited_report.items[0].outcome,
        TransferOutcome::Failed(Error::Conflict { .. })
    ));
    assert_eq!(
        fs::read(&dst_file).expect("dst preserved"),
        b"modified-after-approval"
    );
    assert_eq!(
        fs::read(&src_file).expect("src restored after conflict"),
        b"incoming-data"
    );

    // 2. Concurrent xattr/tag change (same size & mtime, bumped ctime) -> Replace refuses.
    let before_tag = Snapshot::capture(&dst_file).expect("snapshot before tag");
    if gds::service::file_tags::write(&dst_file, &["review".into()]).is_ok() {
        let retagged_report = Batch::planned(
            Mode::Copy,
            vec![PlannedEntry {
                source: src_file.clone(),
                destination_dir: dst_dir.clone(),
                target_name: OsString::from("doc.txt"),
                policy: CollisionPolicy::ReplaceNonDirectory {
                    expected: before_tag,
                },
            }],
        )
        .expect("retagged batch")
        .execute();
        assert!(matches!(
            retagged_report.items[0].outcome,
            TransferOutcome::Failed(Error::Conflict { .. })
        ));
        assert_eq!(
            fs::read(&dst_file).expect("retagged dst preserved"),
            b"modified-after-approval"
        );
    }

    // 3. If the approved destination vanishes before commit, Replace commits via NOREPLACE as Created.
    let vanished_snapshot = Snapshot::capture(&dst_file).expect("snapshot before unlink");
    fs::remove_file(&dst_file).expect("unlink dst");
    let created_report = Batch::planned(
        Mode::Copy,
        vec![PlannedEntry {
            source: src_file.clone(),
            destination_dir: dst_dir.clone(),
            target_name: OsString::from("doc.txt"),
            policy: CollisionPolicy::ReplaceNonDirectory {
                expected: vanished_snapshot,
            },
        }],
    )
    .expect("vanished batch")
    .execute();
    assert!(matches!(
        created_report.items[0].outcome,
        TransferOutcome::Completed(CommittedDestination {
            disposition: CommitDisposition::Created,
            ..
        })
    ));
    assert_eq!(
        fs::read(&dst_file).expect("created after vanish"),
        b"incoming-data"
    );
}

#[test]
fn move_replace_onto_same_inode_hard_link_returns_same_inode_noop() {
    let root = tempfile::tempdir().expect("isolated tempdir");
    let src_dir = root.path().join("src");
    let dst_dir = root.path().join("dst");
    fs::create_dir_all(&src_dir).expect("create src");
    fs::create_dir_all(&dst_dir).expect("create dst");

    let src_link = src_dir.join("linked.txt");
    let dst_link = dst_dir.join("linked.txt");
    fs::write(&src_link, b"same-inode-bytes").expect("write src");
    fs::hard_link(&src_link, &dst_link).expect("create hard link");
    let expected = Snapshot::capture(&dst_link).expect("capture dst snapshot");

    let report = Batch::planned(
        Mode::Move,
        vec![PlannedEntry {
            source: src_link.clone(),
            destination_dir: dst_dir.clone(),
            target_name: OsString::from("linked.txt"),
            policy: CollisionPolicy::ReplaceNonDirectory { expected },
        }],
    )
    .expect("hard link batch")
    .execute();
    assert!(matches!(
        report.items[0].outcome,
        TransferOutcome::SameInodeNoop
    ));
    assert!(src_link.exists());
    assert!(dst_link.exists());
    assert_eq!(
        fs::read(&src_link).expect("read src link"),
        b"same-inode-bytes"
    );
}

#[test]
fn remote_preview_store_enforces_private_modes_readonly_seal_and_stale_sweeps() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let root = tempfile::tempdir().expect("isolated tempdir");
    let preview_root = root.path().join("cache/gds/files/remote-preview");
    let session = PreviewSession::default();
    let store = session.with_root(preview_root.clone());

    // 1. Allocate creates 0o700 root & 0o700 subdir; drop without sealing cleans up immediately.
    let transient = store.allocate().expect("allocate transient preview dir");
    let transient_path = transient.path().to_path_buf();
    assert_eq!(
        fs::symlink_metadata(&preview_root)
            .expect("root meta")
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        fs::symlink_metadata(&transient_path)
            .expect("subdir meta")
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    drop(transient);
    assert!(!transient_path.exists());

    // 2. Sealing sets 0o400 read-only on the downloaded file and registers for session cleanup.
    let active = store.allocate().expect("allocate active preview dir");
    let active_dir = active.path().to_path_buf();
    let preview_file = active_dir.join("invoice.pdf");
    fs::write(&preview_file, b"%PDF-1.7").expect("write downloaded preview");
    let sealed = active
        .seal_and_register(&preview_file)
        .expect("seal downloaded preview");
    assert_eq!(sealed, preview_file);
    assert_eq!(
        fs::symlink_metadata(&sealed)
            .expect("sealed file meta")
            .permissions()
            .mode()
            & 0o777,
        0o400
    );

    // 3. Stale sweep deletes dead-PID dirs (including read-only files inside) while sparing live PID.
    let dead_dir = preview_root.join("p999999999-stale");
    fs::create_dir(&dead_dir).expect("create stale dir");
    fs::write(dead_dir.join("old.txt"), b"stale").expect("write stale file");
    fs::set_permissions(dead_dir.join("old.txt"), fs::Permissions::from_mode(0o400))
        .expect("chmod stale file readonly");
    let live_dir = preview_root.join(format!("p{}-live", std::process::id()));
    fs::create_dir(&live_dir).expect("create live sibling dir");

    let swept = store.sweep_stale().expect("sweep stale previews");
    assert_eq!(swept, 1);
    assert!(!dead_dir.exists());
    assert!(live_dir.exists());
    assert!(active_dir.exists());

    // Another process owner can use the same cache root without sharing the cleanup list.
    let other_session = PreviewSession::default();
    let other_dir = other_session
        .with_root(preview_root.clone())
        .allocate()
        .expect("allocate second session preview");
    let other_path = other_dir.path().join("other.pdf");
    fs::write(&other_path, b"second preview").expect("write second preview");
    other_dir
        .seal_and_register(&other_path)
        .expect("seal second preview");

    drop(store);
    assert_eq!(
        fs::read(&sealed).expect("read retained preview"),
        b"%PDF-1.7"
    );
    session.cleanup();
    assert!(!active_dir.exists());
    assert_eq!(
        fs::read(&other_path).expect("read other owner's preview"),
        b"second preview"
    );
    other_session.cleanup();
    assert!(!other_path.exists());

    // 5. Symlinked preview root is rejected.
    let real_target = root.path().join("real-dir");
    fs::create_dir(&real_target).expect("create real dir");
    let symlink_root = root.path().join("symlink-preview-root");
    symlink(&real_target, &symlink_root).expect("create symlink root");
    let bad_store = session.with_root(symlink_root);
    assert!(bad_store.allocate().is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn rename_exchange_rollback_failure_preserves_staging_with_concurrent_writer_file() {
    use super::{CommitError, SameDeviceMove, Staging};
    use rustix::io::Errno;

    let root = tempfile::tempdir().expect("isolated tempdir");
    let src_dir = root.path().join("src");
    let dst_dir = root.path().join("dst");
    fs::create_dir_all(&src_dir).expect("create src");
    fs::create_dir_all(&dst_dir).expect("create dst");

    // 1. Copy-replace commit path: concurrent writer modifies destination between pre-check and
    //    RENAME_EXCHANGE, and rollback RENAME_EXCHANGE fails -> staging directory is preserved
    //    with the concurrent writer's file intact and Error::StagingCleanup is returned.
    let copy_src = src_dir.join("report.txt");
    let copy_dst = dst_dir.join("report.txt");
    fs::write(&copy_src, b"incoming-copy").expect("write copy src");
    fs::write(&copy_dst, b"approved-original").expect("write copy dst");
    let approved = Snapshot::capture(&copy_dst).expect("capture approved snapshot");

    let prepared = Prepared::new(&Item {
        source: copy_src.clone(),
        destination: copy_dst.clone(),
        policy: CollisionPolicy::ReplaceNonDirectory { expected: approved },
        outcome: TransferOutcome::Failed(Error::Cancelled),
    })
    .expect("prepare copy replace");
    let stage = Staging::new(&prepared.directory).expect("create copy staging");
    fs::write(stage.payload(), b"incoming-copy").expect("write staged payload");

    let mut calls = 0usize;
    let commit_result =
        prepared.commit_staged_payload_with(&stage.payload(), Some(approved), |left, right| {
            calls += 1;
            if calls == 1 {
                // Simulate concurrent writer modifying destination right before exchange.
                fs::write(right, b"concurrent-writer-copy-data").expect("simulate concurrent edit");
                Prepared::rename_exchange(left, right)
            } else {
                Err(Errno::ACCESS)
            }
        });
    assert_eq!(calls, 2);
    let Err(CommitError::RollbackFailed {
        conflict,
        rollback_error,
    }) = commit_result
    else {
        panic!("expected RollbackFailed, got {commit_result:?}");
    };
    let surfaced =
        stage.preserve_after_rollback_failure(&prepared.destination, conflict, rollback_error);
    match surfaced {
        Error::StagingCleanup {
            path: kept,
            source,
            operation,
        } => {
            assert_eq!(source.raw_os_error(), Some(Errno::ACCESS.raw_os_error()));
            assert!(matches!(
                operation.as_deref(),
                Some(Error::Conflict { path }) if path == &prepared.destination
            ));
            assert!(
                kept.exists(),
                "staging directory must survive rollback failure"
            );
            assert_eq!(
                fs::read(kept.join("entry")).expect("concurrent writer file preserved in staging"),
                b"concurrent-writer-copy-data"
            );
        }
        other => panic!("expected Error::StagingCleanup, got {other:?}"),
    }

    // 2. Same-device move-replace path: rollback failure must preserve staging (not restore
    //    the concurrent writer's file onto source!) and surface Error::StagingCleanup.
    let move_src = src_dir.join("move.txt");
    let move_dst = dst_dir.join("move.txt");
    fs::write(&move_src, b"incoming-move").expect("write move src");
    fs::write(&move_dst, b"approved-move-original").expect("write move dst");
    let move_approved = Snapshot::capture(&move_dst).expect("capture move approved snapshot");

    let move_prepared = Prepared::new(&Item {
        source: move_src.clone(),
        destination: move_dst.clone(),
        policy: CollisionPolicy::ReplaceNonDirectory {
            expected: move_approved,
        },
        outcome: TransferOutcome::Failed(Error::Cancelled),
    })
    .expect("prepare move replace");

    let mut move_calls = 0usize;
    let move_result =
        Item::try_same_device_move_with(&move_prepared, Some(move_approved), |left, right| {
            move_calls += 1;
            if move_calls == 1 {
                fs::write(right, b"concurrent-writer-move-data")
                    .expect("simulate concurrent move edit");
                Prepared::rename_exchange(left, right)
            } else {
                Err(Errno::IO)
            }
        });
    assert_eq!(move_calls, 2);
    match move_result {
        SameDeviceMove::Finished(TransferOutcome::Failed(Error::StagingCleanup {
            path: kept,
            source,
            operation,
        })) => {
            assert_eq!(source.raw_os_error(), Some(Errno::IO.raw_os_error()));
            assert!(matches!(
                operation.as_deref(),
                Some(Error::Conflict { path }) if path == &move_prepared.destination
            ));
            assert!(kept.exists(), "move staging directory must be preserved");
            assert_eq!(
                fs::read(kept.join("entry")).expect("concurrent writer file kept in move staging"),
                b"concurrent-writer-move-data"
            );
            assert!(
                !move_src.exists(),
                "concurrent writer file must never be moved back onto source path"
            );
        }
        other => panic!("expected Failed(Error::StagingCleanup), got {other:?}"),
    }
}
