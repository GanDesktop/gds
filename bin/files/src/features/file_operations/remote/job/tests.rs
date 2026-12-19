use std::fs;

use gds::service::{remote::Address, task_manager::Supervisor};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::features::file_operations::remote::mock::MockServer;

fn addr(uri: &str) -> Address {
    Address::parse(uri).expect("valid test remote address")
}

fn mock_res(server: &MockServer, uri: &str) -> Resource {
    Resource::MockRemote {
        address: addr(uri),
        server: server.clone(),
    }
}

async fn run_to_finish(
    job: &mut RemoteTransferJob,
    scope: Scope,
    cancel: CancellationToken,
    mut on_conflict: impl FnMut(&PasteConflict) -> ConflictResolution,
) -> RemoteTransferReport {
    let (tx, _rx) = watch::channel(Progress::default());
    loop {
        match job.step(scope.clone(), cancel.clone(), tx.clone()).await {
            RemoteStep::Finished(report) => return report,
            RemoteStep::Conflict(conflict) => {
                let res = on_conflict(&conflict);
                job.resolve_conflict(&conflict, res);
            }
        }
    }
}

#[test]
fn same_server_sftp_move_uses_atomic_rename_without_copying_bytes() {
    let supervisor = Supervisor::new(false).expect("runtime");
    let scope = supervisor.scope();
    let server = MockServer::new();
    server.mkdir_all("/srv/inbox");
    server.mkdir_all("/srv/archive");
    server.write_file("/srv/inbox/report.txt", b"atomic payload", 100);

    let mut job = RemoteTransferJob::new(
        Mode::Move,
        vec![mock_res(&server, "sftp://alice@host/srv/inbox/report.txt")],
        mock_res(&server, "sftp://alice@host/srv/archive"),
        CopyOptions::default(),
    );

    let report = scope
        .block_on(run_to_finish(
            &mut job,
            scope.clone(),
            CancellationToken::new(),
            |_| panic!("unexpected conflict"),
        ))
        .expect("drive move");

    assert!(report.failures.is_empty());
    assert!(!report.cancelled);
    assert_eq!(report.completed_count, 1);
    assert_eq!(
        report.cut_completed_uris,
        vec!["sftp://alice@host/srv/inbox/report.txt"]
    );
    assert!(!server.exists("/srv/inbox/report.txt"));
    assert_eq!(
        server.read_file("/srv/archive/report.txt").as_deref(),
        Some(b"atomic payload".as_slice())
    );
    assert_eq!(
        server.write_calls(),
        0,
        "same-server move must not stream bytes"
    );
    assert_eq!(
        server.rename_calls(),
        vec![(
            "/srv/inbox/report.txt".to_owned(),
            "/srv/archive/report.txt".to_owned(),
            false
        )]
    );
}

#[test]
fn cross_smb_share_move_copies_verifies_then_removes_source() {
    let supervisor = Supervisor::new(false).expect("runtime");
    let scope = supervisor.scope();
    let server = MockServer::new();
    server.mkdir_all("/share_a/docs");
    server.mkdir_all("/share_b/archive");
    server.write_file("/share_a/docs/budget.csv", b"1,2,3", 200);

    let mut job = RemoteTransferJob::new(
        Mode::Move,
        vec![mock_res(&server, "smb://nas/share_a/docs/budget.csv")],
        mock_res(&server, "smb://nas/share_b/archive"),
        CopyOptions::default(),
    );

    let report = scope
        .block_on(run_to_finish(
            &mut job,
            scope.clone(),
            CancellationToken::new(),
            |_| panic!("unexpected conflict"),
        ))
        .expect("drive cross-share move");

    assert!(report.failures.is_empty());
    assert_eq!(report.completed_count, 1);
    assert!(!server.exists("/share_a/docs/budget.csv"));
    assert_eq!(
        server.read_file("/share_b/archive/budget.csv").as_deref(),
        Some(b"1,2,3".as_slice())
    );
    assert_eq!(
        server.write_calls(),
        1,
        "cross-share SMB move must stream through staging"
    );
}

#[test]
fn local_to_remote_and_remote_to_local_moves_directly_remove_source_after_commit() {
    let supervisor = Supervisor::new(false).expect("runtime");
    let scope = supervisor.scope();
    let local = tempfile::tempdir().expect("local tempdir");
    let server = MockServer::new();
    server.mkdir_all("/srv/upload");

    let local_src = local.path().join("photo.png");
    fs::write(&local_src, b"png-bytes").expect("write local");

    // Local -> Remote move
    let mut upload_job = RemoteTransferJob::new(
        Mode::Move,
        vec![Resource::Local(local_src.clone())],
        mock_res(&server, "sftp://alice@host/srv/upload"),
        CopyOptions::default(),
    );
    let upload_report = scope
        .block_on(run_to_finish(
            &mut upload_job,
            scope.clone(),
            CancellationToken::new(),
            |_| panic!("unexpected conflict"),
        ))
        .expect("drive upload move");
    assert!(upload_report.failures.is_empty());
    assert_eq!(upload_report.cut_completed_paths, vec![local_src.clone()]);
    assert!(
        !local_src.exists(),
        "local source must be removed after verified upload"
    );
    assert_eq!(
        server.read_file("/srv/upload/photo.png").as_deref(),
        Some(b"png-bytes".as_slice())
    );

    // Remote -> Local move
    let download_dir = local.path().join("downloaded");
    fs::create_dir_all(&download_dir).expect("create download dir");
    let mut download_job = RemoteTransferJob::new(
        Mode::Move,
        vec![mock_res(&server, "sftp://alice@host/srv/upload/photo.png")],
        Resource::Local(download_dir.clone()),
        CopyOptions::default(),
    );
    let download_report = scope
        .block_on(run_to_finish(
            &mut download_job,
            scope.clone(),
            CancellationToken::new(),
            |_| panic!("unexpected conflict"),
        ))
        .expect("drive download move");
    assert!(download_report.failures.is_empty());
    assert_eq!(
        download_report.cut_completed_uris,
        vec!["sftp://alice@host/srv/upload/photo.png"]
    );
    assert!(!server.exists("/srv/upload/photo.png"));
    assert_eq!(
        fs::read(download_dir.join("photo.png")).expect("read downloaded"),
        b"png-bytes"
    );
}

#[test]
fn source_removal_failure_preserves_committed_destination_and_withholds_cut_completion() {
    let supervisor = Supervisor::new(false).expect("runtime");
    let scope = supervisor.scope();
    let local = tempfile::tempdir().expect("local tempdir");
    let server = MockServer::new();
    server.write_file("/srv/locked.txt", b"precious", 300);
    server.fail_remove_on("/srv/locked.txt");

    let mut job = RemoteTransferJob::new(
        Mode::Move,
        vec![mock_res(&server, "sftp://alice@host/srv/locked.txt")],
        Resource::Local(local.path().to_path_buf()),
        CopyOptions::default(),
    );

    let report = scope
        .block_on(run_to_finish(
            &mut job,
            scope.clone(),
            CancellationToken::new(),
            |_| panic!("unexpected conflict"),
        ))
        .expect("drive move with remove failure");

    assert_eq!(report.failures.len(), 1);
    assert!(report.cut_completed_uris.is_empty());
    // Destination MUST stay intact (never rolled back / deleted on post-error)!
    assert_eq!(
        fs::read(local.path().join("locked.txt")).expect("committed destination preserved"),
        b"precious"
    );
    assert!(server.exists("/srv/locked.txt"));
}

#[test]
fn interactive_conflicts_support_skip_rename_replace_and_folder_merge_with_apply_all() {
    let supervisor = Supervisor::new(false).expect("runtime");
    let scope = supervisor.scope();
    let server = MockServer::new();
    server.write_file("/src/a.txt", b"new-a", 500);
    server.write_file("/src/b.txt", b"new-b", 500);
    server.write_file("/src/c.txt", b"new-c", 500);
    server.write_file("/src/dir/inside.txt", b"new-inside", 500);
    server.write_file("/dst/a.txt", b"old-a", 100);
    server.write_file("/dst/b.txt", b"old-b", 100);
    server.write_file("/dst/c.txt", b"old-c", 100);
    server.write_file("/dst/dir/existing.txt", b"keep-me", 100);

    let mut job = RemoteTransferJob::new(
        Mode::Move,
        vec![
            mock_res(&server, "sftp://alice@host/src/a.txt"),
            mock_res(&server, "sftp://alice@host/src/b.txt"),
            mock_res(&server, "sftp://alice@host/src/c.txt"),
            mock_res(&server, "sftp://alice@host/src/dir"),
        ],
        mock_res(&server, "sftp://alice@host/dst"),
        CopyOptions::default(),
    );

    let mut prompts = Vec::new();
    let report = scope
        .block_on(run_to_finish(
            &mut job,
            scope.clone(),
            CancellationToken::new(),
            |conflict| {
                let name = conflict.task.target_name.to_string_lossy().into_owned();
                prompts.push((name.clone(), conflict.kind));
                match name.as_str() {
                    "a.txt" => ConflictResolution {
                        action: ConflictAction::Skip,
                        apply_to_all: false,
                    },
                    "b.txt" => ConflictResolution {
                        action: ConflictAction::Rename(conflict.suggestion.clone()),
                        apply_to_all: false,
                    },
                    "c.txt" => ConflictResolution {
                        action: ConflictAction::Replace,
                        apply_to_all: false,
                    },
                    "dir" => ConflictResolution {
                        action: ConflictAction::Merge,
                        apply_to_all: false,
                    },
                    other => panic!("unexpected conflict on {other}"),
                }
            },
        ))
        .expect("drive conflict move");

    assert!(report.failures.is_empty());
    assert_eq!(report.skipped, 1);
    assert_eq!(report.merged_dirs, 1);

    // a.txt skipped -> both source and old destination untouched, NOT in cut_completed_uris
    assert_eq!(
        server.read_file("/src/a.txt").as_deref(),
        Some(b"new-a".as_slice())
    );
    assert_eq!(
        server.read_file("/dst/a.txt").as_deref(),
        Some(b"old-a".as_slice())
    );
    assert!(
        !report
            .cut_completed_uris
            .iter()
            .any(|u| u.ends_with("/a.txt"))
    );

    // b.txt renamed -> moved to b (2).txt, original dst/b.txt untouched
    assert!(!server.exists("/src/b.txt"));
    assert_eq!(
        server.read_file("/dst/b.txt").as_deref(),
        Some(b"old-b".as_slice())
    );
    assert_eq!(
        server.read_file("/dst/b (2).txt").as_deref(),
        Some(b"new-b".as_slice())
    );

    // c.txt replaced -> moved over dst/c.txt
    assert!(!server.exists("/src/c.txt"));
    assert_eq!(
        server.read_file("/dst/c.txt").as_deref(),
        Some(b"new-c".as_slice())
    );

    // dir merged -> inside.txt moved, existing.txt preserved, empty /src/dir cleaned up
    assert!(!server.exists("/src/dir"));
    assert_eq!(
        server.read_file("/dst/dir/inside.txt").as_deref(),
        Some(b"new-inside".as_slice())
    );
    assert_eq!(
        server.read_file("/dst/dir/existing.txt").as_deref(),
        Some(b"keep-me".as_slice())
    );
    assert!(
        report
            .cut_completed_uris
            .iter()
            .any(|u| u.ends_with("/dir"))
    );
}

#[test]
fn same_parent_move_is_silent_noop_and_into_self_and_cross_end_symlinks_are_rejected() {
    let supervisor = Supervisor::new(false).expect("runtime");
    let scope = supervisor.scope();
    let local = tempfile::tempdir().expect("local tempdir");
    let server = MockServer::new();
    server.write_file("/srv/stay.txt", b"keep", 100);
    server.mkdir_all("/srv/folder/sub");
    server.write_symlink("/srv/link", "/etc/passwd");

    // Same-parent move -> silent no-op (no prompt, no error, file stays intact)
    let mut noop_job = RemoteTransferJob::new(
        Mode::Move,
        vec![mock_res(&server, "sftp://alice@host/srv/stay.txt")],
        mock_res(&server, "sftp://alice@host/srv"),
        CopyOptions::default(),
    );
    let noop = scope
        .block_on(run_to_finish(
            &mut noop_job,
            scope.clone(),
            CancellationToken::new(),
            |_| panic!("same-parent move must not prompt conflict"),
        ))
        .expect("drive noop");
    assert!(noop.failures.is_empty());
    assert_eq!(noop.skipped, 0);
    assert_eq!(
        server.read_file("/srv/stay.txt").as_deref(),
        Some(b"keep".as_slice())
    );

    // Move folder into its own descendant -> rejected, source preserved
    let mut into_self_job = RemoteTransferJob::new(
        Mode::Move,
        vec![mock_res(&server, "sftp://alice@host/srv/folder")],
        mock_res(&server, "sftp://alice@host/srv/folder/sub"),
        CopyOptions::default(),
    );
    let into_self = scope
        .block_on(run_to_finish(
            &mut into_self_job,
            scope.clone(),
            CancellationToken::new(),
            |_| panic!("into-self must fail before conflict"),
        ))
        .expect("drive into-self");
    assert_eq!(into_self.failures.len(), 1);
    assert!(server.exists("/srv/folder"));

    // Cross-end move of remote symlink -> rejected without deleting remote symlink
    let mut link_job = RemoteTransferJob::new(
        Mode::Move,
        vec![mock_res(&server, "sftp://alice@host/srv/link")],
        Resource::Local(local.path().to_path_buf()),
        CopyOptions::default(),
    );
    let link_report = scope
        .block_on(run_to_finish(
            &mut link_job,
            scope.clone(),
            CancellationToken::new(),
            |_| panic!("symlink must fail before conflict"),
        ))
        .expect("drive symlink move");
    assert_eq!(link_report.failures.len(), 1);
    assert!(server.exists("/srv/link"));
}
