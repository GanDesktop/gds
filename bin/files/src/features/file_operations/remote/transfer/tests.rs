use super::*;
use gds::service::task_manager::{Scope, Supervisor};

fn staging_entries(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .expect("read destination directory")
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            path.file_name()?
                .to_string_lossy()
                .starts_with(".gds-download-")
                .then_some(path)
        })
        .collect()
}

#[test]
fn nested_download_commits_and_cleans_staging_directory() {
    let supervisor = Supervisor::new(false).expect("test runtime");
    let scope = supervisor.scope();
    let src_root = tempfile::tempdir().expect("source tempdir");
    let dst_root = tempfile::tempdir().expect("destination tempdir");

    let nested = src_root.path().join("bundle/sub");
    std::fs::create_dir_all(&nested).expect("create nested dir");
    std::fs::write(nested.join("notes.txt"), b"hello nested").expect("write nested file");

    let (tx, _rx) = watch::channel(Progress::default());
    let report = scope
        .block_on(copy(
            scope.clone(),
            vec![Resource::Local(src_root.path().join("bundle"))],
            Resource::Local(dst_root.path().to_path_buf()),
            CopyOptions::default(),
            CancellationToken::new(),
            tx,
        ))
        .expect("run download");

    assert!(report.failures.is_empty());
    assert!(!report.cancelled);
    assert_eq!(report.completed.len(), 1);
    assert_eq!(report.undo.len(), 1);
    assert_eq!(
        std::fs::read(dst_root.path().join("bundle/sub/notes.txt")).expect("read committed"),
        b"hello nested"
    );
    assert!(staging_entries(dst_root.path()).is_empty());
}

#[test]
fn destination_collision_and_cancellation_leave_no_staging_directories() {
    let supervisor = Supervisor::new(false).expect("test runtime");
    let scope = supervisor.scope();
    let src_root = tempfile::tempdir().expect("source tempdir");
    let dst_root = tempfile::tempdir().expect("destination tempdir");

    let src_file = src_root.path().join("report.txt");
    let dst_file = dst_root.path().join("report.txt");
    std::fs::write(&src_file, b"incoming").expect("write source");
    std::fs::write(&dst_file, b"existing").expect("write existing destination");

    let (tx, _rx) = watch::channel(Progress::default());
    let collision_report = scope
        .block_on(copy(
            scope.clone(),
            vec![Resource::Local(src_file.clone())],
            Resource::Local(dst_root.path().to_path_buf()),
            CopyOptions::default(),
            CancellationToken::new(),
            tx,
        ))
        .expect("run colliding download");
    assert_eq!(collision_report.failures.len(), 1);
    assert_eq!(
        std::fs::read(&dst_file).expect("read existing"),
        b"existing"
    );
    assert!(staging_entries(dst_root.path()).is_empty());

    // Pre-cancelled download must abort before commit and clean up its staging directory.
    let cancel = CancellationToken::new();
    cancel.cancel();
    let (tx, _rx) = watch::channel(Progress::default());
    let mut work = Work {
        tasks: scope.clone(),
        cancel,
        updates: tx,
        progress: Progress::default(),
        buffer: vec![0; 4096],
    };
    let err = scope
        .block_on(work.download_to_local(
            &Resource::Local(src_file),
            dst_root.path(),
            "fresh.txt",
            CollisionPolicy::Fail,
        ))
        .expect("drive cancelled download")
        .expect_err("cancelled download must fail");
    assert!(matches!(err, Error::Cancelled));
    assert!(!dst_root.path().join("fresh.txt").exists());
    assert!(staging_entries(dst_root.path()).is_empty());
}

#[test]
fn rejected_commit_worker_drops_tempdir_and_cleans_staged_payload() {
    let supervisor = Supervisor::new(false).expect("test runtime");
    let active_scope = supervisor.scope();
    let dst_root = tempfile::tempdir().expect("destination tempdir");

    let staging = tempfile::Builder::new()
        .prefix(".gds-download-")
        .tempdir_in(dst_root.path())
        .expect("create staging tempdir");
    let staged_path = staging.path().join("payload.bin");
    std::fs::write(&staged_path, b"staged bytes").expect("write staged payload");
    let staging_path = staging.path().to_path_buf();
    assert!(staging_path.exists());

    // A default Scope has no executor, so `spawn_blocking_named` rejects the commit closure
    // without running it. Because `TempDir` is moved into the closure, dropping it removes
    // the staging directory automatically.
    let (tx, _rx) = watch::channel(Progress::default());
    let work = Work {
        tasks: Scope::default(),
        cancel: CancellationToken::new(),
        updates: tx,
        progress: Progress::default(),
        buffer: vec![0; 4096],
    };
    let err = active_scope
        .block_on(work.commit_local_staging(
            staging,
            staged_path,
            dst_root.path(),
            "payload.bin",
            CollisionPolicy::Fail,
        ))
        .expect("drive commit")
        .expect_err("rejected commit worker must report task error");
    assert!(matches!(err, Error::Task(_)));
    assert!(!staging_path.exists());
    assert!(staging_entries(dst_root.path()).is_empty());
}

#[cfg(unix)]
#[test]
fn local_upload_open_rejects_symlinks_and_fifos_without_blocking() {
    let supervisor = Supervisor::new(false).expect("test runtime");
    let scope = supervisor.scope();
    let root = tempfile::tempdir().expect("fixture");

    let regular = root.path().join("real.txt");
    std::fs::write(&regular, b"secret").expect("write regular file");
    let link = root.path().join("link.txt");
    std::os::unix::fs::symlink(&regular, &link).expect("create symlink");
    let fifo = root.path().join("pipe");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).expect("create fifo");

    let link_err = scope
        .block_on(Resource::Local(link).open_read(&scope))
        .expect("drive symlink open");
    assert!(matches!(link_err, Err(Error::Io(_))));

    let fifo_err = scope
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(1),
                Resource::Local(fifo).open_read(&scope),
            )
            .await
            .expect("opening FIFO must not block")
        })
        .expect("drive fifo open");
    assert!(matches!(fifo_err, Err(Error::Io(_))));
}

#[cfg(unix)]
#[test]
fn download_into_self_check_does_not_follow_leaf_symlink() {
    let supervisor = Supervisor::new(false).expect("test runtime");
    let scope = supervisor.scope();
    let root = tempfile::tempdir().expect("fixture");
    let dst = root.path().join("dst");
    std::fs::create_dir(&dst).expect("create destination");

    // A symlink pointing at an ancestor of `dst` must not be misclassified as copying a
    // directory into itself, and a dangling symlink must not fail canonicalize with ENOENT.
    let ancestor_link = root.path().join("ancestor-link");
    std::os::unix::fs::symlink(root.path(), &ancestor_link).expect("create ancestor symlink");
    let dangling_link = root.path().join("dangling-link");
    std::os::unix::fs::symlink(root.path().join("missing"), &dangling_link)
        .expect("create dangling symlink");

    let (tx, _rx) = watch::channel(Progress::default());
    let mut work = Work {
        tasks: scope.clone(),
        cancel: CancellationToken::new(),
        updates: tx,
        progress: Progress::default(),
        buffer: vec![0; 4096],
    };
    let ancestor_err = scope
        .block_on(work.download_to_local(
            &Resource::Local(ancestor_link),
            &dst,
            "ancestor-link",
            CollisionPolicy::Fail,
        ))
        .expect("drive ancestor symlink copy")
        .expect_err("symlink copy must be rejected as unsupported");
    assert!(matches!(
        ancestor_err,
        Error::Unsupported("symbolic links and special files")
    ));

    let dangling_err = scope
        .block_on(work.download_to_local(
            &Resource::Local(dangling_link),
            &dst,
            "dangling-link",
            CollisionPolicy::Fail,
        ))
        .expect("drive dangling symlink copy")
        .expect_err("dangling symlink copy must be rejected as unsupported");
    assert!(matches!(
        dangling_err,
        Error::Unsupported("symbolic links and special files")
    ));
}
