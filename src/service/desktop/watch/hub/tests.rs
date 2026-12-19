use super::*;
use notify::event::{CreateKind, Flag};
use std::{fs, sync::mpsc, time::Duration};

fn recv_matching(rx: &mpsc::Receiver<Vec<PathBuf>>, expected: &Path) {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for event containing {}",
            expected.display()
        );
        let paths = rx
            .recv_timeout(remaining)
            .unwrap_or_else(|_| panic!("timed out waiting for {}", expected.display()));
        if paths.iter().any(|path| path == expected) {
            return;
        }
    }
}

fn drain_quiet(rx: &mpsc::Receiver<Vec<PathBuf>>) {
    while rx.recv_timeout(Duration::from_millis(120)).is_ok() {}
}

fn assert_no_event(rx: &mpsc::Receiver<Vec<PathBuf>>, msg: &str) {
    assert!(
        rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "{msg}"
    );
}

#[test]
fn deduplicates_shared_watcher_and_stops_when_last_subscription_drops() {
    let dir = tempfile::tempdir().expect("tempdir");
    let hub = WatchHub::new();
    assert!(!hub.has_active_watcher());
    assert_eq!(hub.active_watch_count(), 0);

    let (tx_a, rx_a) = mpsc::channel();
    let (tx_b, rx_b) = mpsc::channel();
    let mut sub_a = hub.subscribe(move |res| {
        if let Ok(event) = res {
            let _ = tx_a.send(event.paths.clone());
        }
    });
    let mut sub_b = hub.subscribe(move |res| {
        if let Ok(event) = res {
            let _ = tx_b.send(event.paths.clone());
        }
    });

    sub_a
        .replace_watches(vec![WatchRequest {
            path: dir.path().to_path_buf(),
            mode: RecursiveMode::NonRecursive,
            required: true,
        }])
        .expect("sub_a watch");
    sub_b
        .replace_watches(vec![WatchRequest {
            path: dir.path().to_path_buf(),
            mode: RecursiveMode::NonRecursive,
            required: true,
        }])
        .expect("sub_b watch");

    assert!(hub.has_active_watcher());
    assert_eq!(hub.active_watch_count(), 1);

    let first = dir.path().join("first.txt");
    fs::write(&first, "1").expect("write first");
    recv_matching(&rx_a, &first);
    recv_matching(&rx_b, &first);

    drop(sub_a);
    assert!(hub.has_active_watcher());
    assert_eq!(hub.active_watch_count(), 1);

    drain_quiet(&rx_b);
    let second = dir.path().join("second.txt");
    fs::write(&second, "2").expect("write second");
    recv_matching(&rx_b, &second);

    sub_b.replace_watches(Vec::new()).expect("clear sub_b");
    assert!(!hub.has_active_watcher());
    assert_eq!(hub.active_watch_count(), 0);
}

#[cfg(unix)]
#[test]
fn symlink_and_real_directory_coexist_with_alias_rewriting() {
    let root = tempfile::tempdir().expect("tempdir");
    let real = root.path().join("real");
    let link = root.path().join("link");
    fs::create_dir(&real).expect("create real dir");
    std::os::unix::fs::symlink(&real, &link).expect("create symlink");

    let hub = WatchHub::new();
    let (tx_link, rx_link) = mpsc::channel();
    let (tx_real, rx_real) = mpsc::channel();

    let mut sub_link = hub.subscribe(move |res| {
        if let Ok(event) = res {
            let _ = tx_link.send(event.paths.clone());
        }
    });
    let mut sub_real = hub.subscribe(move |res| {
        if let Ok(event) = res {
            let _ = tx_real.send(event.paths.clone());
        }
    });

    let active_link = sub_link
        .replace_watches(vec![WatchRequest {
            path: link.clone(),
            mode: RecursiveMode::NonRecursive,
            required: true,
        }])
        .expect("watch symlink");
    assert_eq!(active_link, vec![link.clone()]);

    let active_real = sub_real
        .replace_watches(vec![WatchRequest {
            path: real.clone(),
            mode: RecursiveMode::NonRecursive,
            required: true,
        }])
        .expect("watch real");
    assert_eq!(active_real, vec![real.clone()]);

    assert_eq!(hub.active_watch_count(), 1);

    fs::write(real.join("one.txt"), "one").expect("write one");
    recv_matching(&rx_link, &link.join("one.txt"));
    recv_matching(&rx_real, &real.join("one.txt"));

    // Dropping the real-path subscriber must leave the symlink subscriber alive and rewritten.
    drop(sub_real);
    assert!(hub.has_active_watcher());
    assert_eq!(hub.active_watch_count(), 1);

    drain_quiet(&rx_link);
    fs::write(real.join("two.txt"), "two").expect("write two");
    recv_matching(&rx_link, &link.join("two.txt"));

    // Dropping the symlink subscriber tears down the hub watcher cleanly.
    drop(sub_link);
    assert!(!hub.has_active_watcher());
    assert_eq!(hub.active_watch_count(), 0);
}

#[cfg(unix)]
#[test]
fn replaced_directory_inode_is_rebound_on_refresh() {
    let root = tempfile::tempdir().expect("tempdir");
    let current = root.path().join("current");
    let replacement = root.path().join("replacement");
    let retired = root.path().join("retired");
    fs::create_dir(&current).expect("create current");
    fs::create_dir(&replacement).expect("create replacement");

    let hub = WatchHub::new();
    let (tx, rx) = mpsc::channel();
    let mut sub = hub.subscribe(move |res| {
        if let Ok(event) = res {
            let _ = tx.send(event.paths.clone());
        }
    });

    sub.replace_watches(vec![WatchRequest {
        path: current.clone(),
        mode: RecursiveMode::NonRecursive,
        required: true,
    }])
    .expect("watch current");

    fs::rename(&current, &retired).expect("move old dir aside");
    fs::rename(&replacement, &current).expect("move replacement into place");

    sub.replace_watches(vec![WatchRequest {
        path: current.clone(),
        mode: RecursiveMode::NonRecursive,
        required: true,
    }])
    .expect("rebind replaced dir");
    drain_quiet(&rx);

    let after = current.join("after.txt");
    fs::write(&after, "updated").expect("write in replacement dir");
    recv_matching(&rx, &after);
}

#[test]
fn transactional_rollback_preserves_previous_watches_on_fatal_error() {
    let root = tempfile::tempdir().expect("tempdir");
    let kept = root.path().join("kept");
    let extra = root.path().join("extra");
    let denied = root.path().join("denied");
    fs::create_dir(&kept).expect("create kept");
    fs::create_dir(&extra).expect("create extra");
    fs::create_dir(&denied).expect("create denied");

    let hub = WatchHub::new();
    let (tx, rx) = mpsc::channel();
    let mut sub = hub.subscribe(move |res| {
        if let Ok(event) = res {
            let _ = tx.send(event.paths.clone());
        }
    });

    sub.replace_watches(vec![WatchRequest {
        path: kept.clone(),
        mode: RecursiveMode::NonRecursive,
        required: true,
    }])
    .expect("initial watch");
    assert_eq!(hub.active_watch_count(), 1);

    // Fail on a required directory after `extra` was already added: rollback must drop `extra`.
    let err = sub
        .replace_watches_with(
            vec![
                WatchRequest {
                    path: extra.clone(),
                    mode: RecursiveMode::NonRecursive,
                    required: true,
                },
                WatchRequest {
                    path: denied.clone(),
                    mode: RecursiveMode::NonRecursive,
                    required: true,
                },
            ],
            |watcher, path, mode| {
                if path == denied {
                    Err(notify::Error::io(
                        std::io::ErrorKind::PermissionDenied.into(),
                    ))
                } else {
                    watcher.watch(path, mode)
                }
            },
        )
        .expect_err("required failure must return error");
    assert!(matches!(err.kind, notify::ErrorKind::Io(_)));
    assert_eq!(hub.active_watch_count(), 1);

    // Fail on `MaxFilesWatch` even when `required == false`.
    let max_err = sub
        .replace_watches_with(
            vec![
                WatchRequest {
                    path: extra.clone(),
                    mode: RecursiveMode::NonRecursive,
                    required: false,
                },
                WatchRequest {
                    path: denied.clone(),
                    mode: RecursiveMode::NonRecursive,
                    required: false,
                },
            ],
            |watcher, path, mode| {
                if path == denied {
                    Err(notify::Error::new(notify::ErrorKind::MaxFilesWatch))
                } else {
                    watcher.watch(path, mode)
                }
            },
        )
        .expect_err("MaxFilesWatch must fail and roll back");
    assert!(matches!(max_err.kind, notify::ErrorKind::MaxFilesWatch));
    assert_eq!(hub.active_watch_count(), 1);

    // Previous `kept` watch remains active while rolled-back `extra` delivers nothing.
    let extra_file = extra.join("ignored.txt");
    fs::write(&extra_file, "x").expect("write extra");
    assert_no_event(&rx, "rolled-back watch must not emit events");

    let kept_file = kept.join("alive.txt");
    fs::write(&kept_file, "ok").expect("write kept");
    recv_matching(&rx, &kept_file);
}

#[test]
fn recursive_and_non_recursive_coexist_upgrade_and_downgrade() {
    let root = tempfile::tempdir().expect("tempdir");
    let nested = root.path().join("nested");
    fs::create_dir(&nested).expect("create nested");

    let hub = WatchHub::new();
    let (tx_nonrec, rx_nonrec) = mpsc::channel();
    let (tx_rec, rx_rec) = mpsc::channel();

    let mut sub_nonrec = hub.subscribe(move |res| {
        if let Ok(event) = res {
            let _ = tx_nonrec.send(event.paths.clone());
        }
    });
    let mut sub_rec = hub.subscribe(move |res| {
        if let Ok(event) = res {
            let _ = tx_rec.send(event.paths.clone());
        }
    });

    sub_nonrec
        .replace_watches(vec![WatchRequest {
            path: root.path().to_path_buf(),
            mode: RecursiveMode::NonRecursive,
            required: true,
        }])
        .expect("non-recursive watch");
    assert_eq!(
        hub.effective_mode(root.path()),
        Some(RecursiveMode::NonRecursive)
    );

    // Adding a recursive subscriber upgrades the shared watch mode.
    sub_rec
        .replace_watches(vec![WatchRequest {
            path: root.path().to_path_buf(),
            mode: RecursiveMode::Recursive,
            required: true,
        }])
        .expect("recursive watch");
    assert_eq!(hub.active_watch_count(), 1);
    assert_eq!(
        hub.effective_mode(root.path()),
        Some(RecursiveMode::Recursive)
    );
    drain_quiet(&rx_nonrec);
    drain_quiet(&rx_rec);

    let deep = nested.join("deep.txt");
    fs::write(&deep, "deep").expect("write deep");
    recv_matching(&rx_rec, &deep);
    assert_no_event(
        &rx_nonrec,
        "non-recursive subscriber must not receive nested events",
    );

    // Dropping the recursive subscriber downgrades the shared watch back to non-recursive.
    drop(sub_rec);
    assert_eq!(hub.active_watch_count(), 1);
    assert_eq!(
        hub.effective_mode(root.path()),
        Some(RecursiveMode::NonRecursive)
    );
    drain_quiet(&rx_nonrec);

    let deep_after = nested.join("deep_after.txt");
    fs::write(&deep_after, "deep2").expect("write deep_after");
    assert_no_event(
        &rx_nonrec,
        "downgraded watch must not receive nested events",
    );

    let top = root.path().join("top.txt");
    fs::write(&top, "top").expect("write top");
    recv_matching(&rx_nonrec, &top);
}

#[test]
fn isolates_non_overlapping_watches_and_fans_out_rescan_and_errors() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir_a = root.path().join("a");
    let dir_b = root.path().join("b");
    fs::create_dir(&dir_a).expect("create a");
    fs::create_dir(&dir_b).expect("create b");

    let hub = WatchHub::new();
    let (tx_a, rx_a) = mpsc::channel();
    let (tx_b, rx_b) = mpsc::channel();
    let (tx_idle, rx_idle) = mpsc::channel();

    let mut sub_a = hub.subscribe(move |res| match res {
        Ok(event) => {
            let _ = tx_a.send(event.paths.clone());
        }
        Err(_) => {
            let _ = tx_a.send(vec![PathBuf::from("<err>")]);
        }
    });
    let mut sub_b = hub.subscribe(move |res| match res {
        Ok(event) => {
            let _ = tx_b.send(event.paths.clone());
        }
        Err(_) => {
            let _ = tx_b.send(vec![PathBuf::from("<err>")]);
        }
    });
    let _sub_idle = hub.subscribe(move |res| match res {
        Ok(event) => {
            let _ = tx_idle.send(event.paths.clone());
        }
        Err(_) => {
            let _ = tx_idle.send(vec![PathBuf::from("<err>")]);
        }
    });

    sub_a
        .replace_watches(vec![WatchRequest {
            path: dir_a.clone(),
            mode: RecursiveMode::NonRecursive,
            required: true,
        }])
        .expect("watch a");
    sub_b
        .replace_watches(vec![WatchRequest {
            path: dir_b.clone(),
            mode: RecursiveMode::NonRecursive,
            required: true,
        }])
        .expect("watch b");

    let file_a = dir_a.join("only_a.txt");
    fs::write(&file_a, "a").expect("write a");
    recv_matching(&rx_a, &file_a);
    assert_no_event(&rx_b, "dir_b subscriber must not receive dir_a event");
    assert_no_event(&rx_idle, "idle subscriber must not receive dir_a event");
    drain_quiet(&rx_a);
    drain_quiet(&rx_b);

    // Rescan events fan out to all active subscribers, not idle ones.
    let rescan = notify::Event::new(notify::EventKind::Create(CreateKind::File))
        .add_path(root.path().join("other"))
        .set_flag(Flag::Rescan);
    dispatch_event(&hub.inner.dispatch, Ok(rescan));
    recv_matching(&rx_a, &root.path().join("other"));
    recv_matching(&rx_b, &root.path().join("other"));
    assert_no_event(&rx_idle, "idle subscriber must not receive rescan");

    // Errors fan out to all active subscribers, not idle ones.
    dispatch_event(
        &hub.inner.dispatch,
        Err(notify::Error::generic("simulated failure")),
    );
    recv_matching(&rx_a, Path::new("<err>"));
    recv_matching(&rx_b, Path::new("<err>"));
    assert_no_event(&rx_idle, "idle subscriber must not receive errors");
}

#[test]
fn missing_only_watches_release_platform_thread_and_require_any_retains_previous() {
    let root = tempfile::tempdir().expect("tempdir");
    let existing = root.path().join("existing");
    let missing = root.path().join("missing");
    fs::create_dir(&existing).expect("create existing");

    let hub = WatchHub::new();
    let (tx, rx) = mpsc::channel();
    let mut sub = hub.subscribe(move |res| {
        if let Ok(event) = res {
            let _ = tx.send(event.paths.clone());
        }
    });

    let active = sub
        .replace_watches(vec![WatchRequest {
            path: missing.clone(),
            mode: RecursiveMode::NonRecursive,
            required: false,
        }])
        .expect("missing optional watch is skipped");
    assert!(active.is_empty());
    assert!(!hub.has_active_watcher());

    sub.replace_watches_requiring_any(vec![
        WatchRequest {
            path: existing.clone(),
            mode: RecursiveMode::NonRecursive,
            required: false,
        },
        WatchRequest {
            path: missing.clone(),
            mode: RecursiveMode::NonRecursive,
            required: false,
        },
    ])
    .expect("existing succeeds while missing is skipped");
    assert_eq!(hub.active_watch_count(), 1);

    let err = sub
        .replace_watches_inner(
            vec![WatchRequest {
                path: root.path().join("denied"),
                mode: RecursiveMode::NonRecursive,
                required: false,
            }],
            true,
            |_watcher, _path, _mode| {
                Err(notify::Error::io(
                    std::io::ErrorKind::PermissionDenied.into(),
                ))
            },
        )
        .expect_err("require_any fails when zero paths become active");
    assert!(matches!(err.kind, notify::ErrorKind::Io(_)));

    let file = existing.join("still_here.txt");
    fs::write(&file, "ok").expect("write existing");
    recv_matching(&rx, &file);
}
