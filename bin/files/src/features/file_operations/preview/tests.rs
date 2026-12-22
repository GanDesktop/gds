use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};

use gds::service::task_manager::Supervisor;

use super::{PreviewDirGuard, PreviewSession};

#[test]
fn preview_store_enforces_private_modes_readonly_seal_and_stale_sweeps() {
    let root = tempfile::tempdir().expect("isolated tempdir");
    let preview_root = root.path().join("cache/gds/files/preview");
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

    // 2. Sealing sets 0o400 read-only on the staged file and registers for session cleanup.
    let active = store.allocate().expect("allocate active preview dir");
    let active_dir = active.path().to_path_buf();
    let preview_file = active_dir.join("invoice.pdf");
    fs::write(&preview_file, b"%PDF-1.7").expect("write staged preview");
    let sealed = active
        .seal_and_register(&preview_file)
        .expect("seal staged preview");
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

    // 4. Another process owner can use the same cache root without sharing the cleanup list.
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

#[test]
fn store_named_rejects_non_single_segment_subdirs() {
    let session = PreviewSession::default();
    for bad in ["", ".", "..", "a/b", "/abs", "nested/dir"] {
        let err = session
            .store_named(bad)
            .expect_err("invalid subdir must be rejected");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    }
}

#[test]
fn preview_dir_guard_cleans_up_via_scope_on_cleanup_now_and_drop() {
    let root = tempfile::tempdir().expect("isolated tempdir");
    let preview_root = root.path().join("preview");
    let session = PreviewSession::default();
    let store = session.with_root(preview_root);
    let supervisor = Supervisor::new(false).expect("tokio supervisor");
    let scope = supervisor.scope();

    let dir_explicit = store.allocate().expect("allocate explicit guard dir");
    let explicit_path = dir_explicit.path().to_path_buf();
    assert!(explicit_path.exists());

    let dir_dropped = store.allocate().expect("allocate dropped guard dir");
    let dropped_path = dir_dropped.path().to_path_buf();
    assert!(dropped_path.exists());

    supervisor
        .block_on(async {
            let mut guard = PreviewDirGuard::new(scope.clone(), dir_explicit);
            assert_eq!(guard.path(), Some(explicit_path.as_path()));
            guard.cleanup_now().await;
            assert!(guard.path().is_none());
            assert!(!explicit_path.exists());

            let dropped_guard = PreviewDirGuard::new(scope.clone(), dir_dropped);
            assert_eq!(dropped_guard.path(), Some(dropped_path.as_path()));
            drop(dropped_guard);
        })
        .expect("run preview guard checks");

    supervisor.shutdown();
    assert!(!dropped_path.exists());
}

#[test]
fn archive_preview_subdir_is_included_in_startup_sweep_and_sweeps_stale_dirs() {
    assert!(super::SWEEP_SUBDIRS.contains(&"archive-preview"));

    let root = tempfile::tempdir().expect("isolated tempdir");
    let archive_preview_root = root.path().join("cache/gds/files/archive-preview");
    let session = PreviewSession::default();
    let store = session.with_root(archive_preview_root.clone());
    let stale_handle = store.allocate().expect("allocate archive preview root");
    let stale_path = stale_handle.path().to_path_buf();
    let dead_dir = archive_preview_root.join("p999999999-crashed");
    fs::create_dir(&dead_dir).expect("create stale archive preview dir");
    fs::write(dead_dir.join("cached.txt"), b"stale").expect("write stale file");

    let swept = store.sweep_stale().expect("sweep archive previews");
    assert_eq!(swept, 1);
    assert!(!dead_dir.exists());
    drop(stale_handle);
    assert!(!stale_path.exists());
}
