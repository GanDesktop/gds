use super::*;

#[test]
fn decode_transfer_key_trims_trailing_nuls_and_rejects_malformed_inputs() {
    assert_eq!(decode_transfer_key(b"123456"), Some("123456".to_owned()));
    assert_eq!(
        decode_transfer_key(b"transfer-key\0"),
        Some("transfer-key".to_owned())
    );
    assert_eq!(
        decode_transfer_key(b"  transfer-key\0\0\n"),
        Some("transfer-key".to_owned())
    );
    assert_eq!(decode_transfer_key(b""), None);
    assert_eq!(decode_transfer_key(b"\0\0"), None);
    assert_eq!(decode_transfer_key(b"bad\nkey"), None);
    assert_eq!(decode_transfer_key(b"bad\0mid"), None);
    assert_eq!(decode_transfer_key(&[0xFF, 0xFE]), None);
    assert_eq!(decode_transfer_key(&vec![b'a'; MAX_KEY_BYTES + 1]), None);
}

#[test]
fn export_files_blocking_rejects_work_on_cancelled_scope() {
    let supervisor = crate::service::task_manager::Supervisor::new(false).expect("supervisor");
    let scope = supervisor.scope();
    scope.cancel();
    let result = export_files_blocking(
        &scope,
        &[PathBuf::from("/tmp/should-not-run")],
        TransferAccess::Writable,
        DEFAULT_EXPORT_TIMEOUT,
    );
    assert!(result.is_none());
    supervisor.shutdown();
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[test]
fn open_path_fds_handles_files_directories_symlinks_and_rejects_missing_atomically() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("doc.txt");
    let subdir = dir.path().join("folder");
    let symlink = dir.path().join("doc-link.txt");
    let dangling = dir.path().join("dangling-link");
    std::fs::write(&file, b"hello").expect("write file");
    std::fs::create_dir(&subdir).expect("create subdir");
    std::os::unix::fs::symlink(&file, &symlink).expect("create symlink");
    std::os::unix::fs::symlink(dir.path().join("missing"), &dangling)
        .expect("create dangling symlink");

    let fds =
        unix_portal::open_path_fds(&[file.clone(), subdir.clone(), symlink.clone(), file.clone()])
            .expect("files, dirs, and valid symlinks open with O_PATH");
    assert_eq!(fds.len(), 3, "duplicates are deduplicated");
    assert!(unix_portal::is_fd_valid(&subdir));

    assert!(matches!(
        unix_portal::open_path_fds(&[PathBuf::from("relative/path.txt")]),
        Err(Error::InvalidPath(_))
    ));
    assert!(matches!(
        unix_portal::open_path_fds(&[file, dangling]),
        Err(Error::Open { .. })
    ));
    assert!(matches!(
        unix_portal::open_path_fds(&[]),
        Err(Error::EmptyPaths)
    ));
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[tokio::test]
async fn mock_file_transfer_portal_batches_files_and_dirs_and_rolls_back_on_error() {
    use std::collections::HashMap;
    use std::os::fd::AsRawFd;
    use std::sync::{Arc, Mutex};
    use tokio::net::UnixStream;
    use tokio::sync::Notify;
    use tokio_util::sync::CancellationToken;
    use zbus::{
        conn::Builder,
        interface,
        zvariant::{OwnedFd as ZbusOwnedFd, OwnedValue},
    };

    #[derive(Default)]
    struct PortalState {
        next_id: u32,
        start_options: Vec<(Option<bool>, Option<bool>)>,
        batch_sizes: Vec<usize>,
        stopped: Vec<String>,
        fail_on_batch: Option<usize>,
        block_on_batch: Option<(usize, Arc<Notify>, Arc<Notify>)>,
        stored_paths: HashMap<String, Vec<String>>,
    }

    struct MockFileTransfer {
        state: Arc<Mutex<PortalState>>,
    }

    #[interface(name = "org.freedesktop.portal.FileTransfer")]
    impl MockFileTransfer {
        fn start_transfer(&self, options: HashMap<String, OwnedValue>) -> String {
            let mut state = self.state.lock().expect("state lock");
            state.next_id += 1;
            let writeable = options
                .get("writeable")
                .and_then(|v| bool::try_from(v).ok());
            let autostop = options.get("autostop").and_then(|v| bool::try_from(v).ok());
            state.start_options.push((writeable, autostop));
            format!("key-{}", state.next_id)
        }

        async fn add_files(
            &self,
            key: String,
            fds: Vec<ZbusOwnedFd>,
            _options: HashMap<String, OwnedValue>,
        ) -> zbus::fdo::Result<()> {
            let gate = {
                let state = self.state.lock().expect("state lock");
                let batch_index = state.batch_sizes.len() + 1;
                state
                    .block_on_batch
                    .as_ref()
                    .filter(|(target, _, _)| *target == batch_index)
                    .map(|(_, entered, release)| (Arc::clone(entered), Arc::clone(release)))
            };
            if let Some((entered, release)) = gate {
                entered.notify_waiters();
                release.notified().await;
            }
            let mut state = self.state.lock().expect("state lock");
            let batch_index = state.batch_sizes.len() + 1;
            if state.fail_on_batch == Some(batch_index) {
                return Err(zbus::fdo::Error::Failed("simulated batch failure".into()));
            }
            state.batch_sizes.push(fds.len());
            let entry = state.stored_paths.entry(key).or_default();
            for fd in fds {
                // Verify every received descriptor is a valid open FD.
                let raw = fd.as_raw_fd();
                assert!(raw >= 0);
                let link = format!("/proc/self/fd/{raw}");
                let path = std::fs::read_link(&link)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| format!("/exported/{}", entry.len()));
                entry.push(path);
            }
            Ok(())
        }

        fn retrieve_files(
            &self,
            key: String,
            _options: HashMap<String, OwnedValue>,
        ) -> zbus::fdo::Result<Vec<String>> {
            let state = self.state.lock().expect("state lock");
            state
                .stored_paths
                .get(&key)
                .cloned()
                .ok_or_else(|| zbus::fdo::Error::Failed("unknown transfer key".into()))
        }

        fn stop_transfer(&self, key: String) {
            let mut state = self.state.lock().expect("state lock");
            state.stopped.push(key.clone());
            state.stored_paths.remove(&key);
        }

        #[zbus(property)]
        fn version(&self) -> u32 {
            1
        }
    }

    let (server_sock, client_sock) = UnixStream::pair().expect("unix socket pair");
    let state = Arc::new(Mutex::new(PortalState::default()));
    let guid = zbus::Guid::generate();

    let server_fut = Builder::unix_stream(server_sock)
        .p2p()
        .server(guid)
        .expect("server guid")
        .serve_at(
            "/org/freedesktop/portal/documents",
            MockFileTransfer {
                state: Arc::clone(&state),
            },
        )
        .expect("serve mock interface")
        .build();
    let client_fut = Builder::unix_stream(client_sock).p2p().build();
    let (_server_conn, client_conn) =
        tokio::try_join!(server_fut, client_fut).expect("p2p dbus connections established");

    let proxy = ashpd::documents::file_transfer::FileTransfer::with_connection(client_conn)
        .await
        .expect("proxy connected");

    // 1. Export 18 files + 2 directories (20 total -> 16 + 4 batches) using scoped blocking open.
    let scope =
        crate::service::task_manager::Scope::with_handle(tokio::runtime::Handle::current(), false);
    let temp = tempfile::tempdir().expect("tempdir");
    let mut paths = Vec::new();
    for idx in 0..18 {
        let p = temp.path().join(format!("item-{idx:02}.txt"));
        std::fs::write(&p, b"data").expect("write item");
        paths.push(p);
    }
    for idx in 0..2 {
        let d = temp.path().join(format!("dir-{idx:02}"));
        std::fs::create_dir(&d).expect("create dir");
        paths.push(d);
    }

    let cancel = CancellationToken::new();
    let fds = unix_portal::open_path_fds_in(&scope, &paths, &cancel, None)
        .await
        .expect("open descriptors on blocking pool");
    let key = unix_portal::export_files_with_proxy(
        &proxy,
        fds,
        ExportOptions::new(TransferAccess::Writable),
        &cancel,
        None,
    )
    .await
    .expect("20 entries exported in two batches");
    assert_eq!(key, "key-1");

    let retrieved = unix_portal::retrieve_files_with_proxy(&proxy, &key)
        .await
        .expect("retrieve succeeds");
    assert_eq!(retrieved.len(), 20);
    assert_eq!(retrieved, paths);
    {
        let guard = state.lock().expect("state lock");
        assert_eq!(guard.start_options, vec![(Some(true), Some(true))]);
        assert_eq!(guard.batch_sizes, vec![16, 4]);
        assert!(guard.stopped.is_empty());
    }

    // 2. Simulate batch-2 failure -> must atomically call StopTransfer(key-2).
    {
        let mut guard = state.lock().expect("state lock");
        guard.batch_sizes.clear();
        guard.fail_on_batch = Some(2);
    }
    let fds = unix_portal::open_path_fds(&paths).expect("open descriptors");
    let err = unix_portal::export_files_with_proxy(
        &proxy,
        fds,
        ExportOptions::new(TransferAccess::ReadOnly),
        &cancel,
        None,
    )
    .await
    .expect_err("second batch fails");
    assert!(matches!(err, Error::Portal(_)));
    {
        let guard = state.lock().expect("state lock");
        assert_eq!(guard.batch_sizes, vec![16]);
        assert_eq!(guard.stopped, vec!["key-2".to_owned()]);
    }

    // 3. Simulate cancellation during batch-2 AddFiles -> must roll back key-3 via StopTransfer.
    let cancel_entered = Arc::new(Notify::new());
    let cancel_release = Arc::new(Notify::new());
    let entered_wait = cancel_entered.clone().notified_owned();
    {
        let mut guard = state.lock().expect("state lock");
        guard.batch_sizes.clear();
        guard.fail_on_batch = None;
        guard.block_on_batch = Some((2, Arc::clone(&cancel_entered), Arc::clone(&cancel_release)));
    }
    let cancel_token = CancellationToken::new();
    let cancel_trigger = cancel_token.clone();
    let trigger_task = tokio::spawn(async move {
        entered_wait.await;
        cancel_trigger.cancel();
    });
    let fds = unix_portal::open_path_fds(&paths).expect("open descriptors");
    let err = unix_portal::export_files_with_proxy(
        &proxy,
        fds,
        ExportOptions::new(TransferAccess::ReadOnly),
        &cancel_token,
        None,
    )
    .await
    .expect_err("cancellation aborts export");
    trigger_task.await.expect("join cancel trigger");
    cancel_release.notify_waiters();
    assert!(matches!(err, Error::Cancelled));
    {
        let guard = state.lock().expect("state lock");
        assert_eq!(guard.stopped, vec!["key-2".to_owned(), "key-3".to_owned()]);
    }

    // 4. Simulate timeout during batch-2 AddFiles -> must roll back key-4 via StopTransfer.
    let timeout_entered = Arc::new(Notify::new());
    let timeout_release = Arc::new(Notify::new());
    {
        let mut guard = state.lock().expect("state lock");
        guard.batch_sizes.clear();
        guard.block_on_batch = Some((
            2,
            Arc::clone(&timeout_entered),
            Arc::clone(&timeout_release),
        ));
    }
    let fds = unix_portal::open_path_fds(&paths).expect("open descriptors");
    let err = unix_portal::export_files_with_proxy(
        &proxy,
        fds,
        ExportOptions::new(TransferAccess::ReadOnly),
        &CancellationToken::new(),
        Some(tokio::time::Instant::now() + Duration::from_millis(150)),
    )
    .await
    .expect_err("timeout aborts export");
    timeout_release.notify_waiters();
    assert!(matches!(err, Error::Timeout));
    {
        let guard = state.lock().expect("state lock");
        assert_eq!(
            guard.stopped,
            vec!["key-2".to_owned(), "key-3".to_owned(), "key-4".to_owned()]
        );
    }
}
