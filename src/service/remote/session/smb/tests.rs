use super::*;
use std::{
    collections::HashSet,
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
use tokio::sync::{Notify, oneshot};

struct FakeHandle {
    generation: u64,
    connected_shares: SyncMutex<HashSet<String>>,
    closed: AtomicBool,
}

struct FakeBackend {
    next_generation: AtomicU64,
    connect_calls: AtomicUsize,
    close_calls: AtomicUsize,
    fail_connect_on_generation: SyncMutex<Option<u64>>,
    slow_share: SyncMutex<Option<(String, Arc<Notify>, Arc<Notify>)>>,
}

impl FakeBackend {
    fn new() -> Self {
        Self {
            next_generation: AtomicU64::new(0),
            connect_calls: AtomicUsize::new(0),
            close_calls: AtomicUsize::new(0),
            fail_connect_on_generation: SyncMutex::new(None),
            slow_share: SyncMutex::new(None),
        }
    }

    fn block_share(&self, share: &str) -> (Arc<Notify>, Arc<Notify>) {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        *self.slow_share.lock().expect("slow_share lock") =
            Some((share.to_owned(), Arc::clone(&entered), Arc::clone(&release)));
        (entered, release)
    }

    fn fail_generation_connect(&self, generation: u64) {
        *self
            .fail_connect_on_generation
            .lock()
            .expect("fail_connect lock") = Some(generation);
    }
}

impl SmbBackend for FakeBackend {
    type Handle = FakeHandle;

    fn create_client(&self) -> Self::Handle {
        let generation = self.next_generation.fetch_add(1, Ordering::SeqCst);
        FakeHandle {
            generation,
            connected_shares: SyncMutex::new(HashSet::new()),
            closed: AtomicBool::new(false),
        }
    }

    async fn connect_share(&self, client: &Self::Handle, share: &str) -> Result<(), Error> {
        self.connect_calls.fetch_add(1, Ordering::SeqCst);
        let gate = {
            let guard = self.slow_share.lock().expect("slow_share lock");
            guard
                .as_ref()
                .filter(|(target, _, _)| target == share)
                .map(|(_, entered, release)| (Arc::clone(entered), Arc::clone(release)))
        };
        if let Some((entered, release)) = gate {
            entered.notify_waiters();
            release.notified().await;
        }
        let should_fail = *self
            .fail_connect_on_generation
            .lock()
            .expect("fail_connect lock")
            == Some(client.generation);
        if should_fail {
            return Err(Error::protocol(
                "SMB share connection",
                anyhow::anyhow!("reconnect refused on gen {}", client.generation),
            ));
        }
        // Mirror smb-0.10.2's internal share map: duplicate connect on the same handle is a no-op.
        client
            .connected_shares
            .lock()
            .expect("connected_shares lock")
            .insert(share.to_owned());
        Ok(())
    }

    async fn close_client(&self, client: &Self::Handle) -> Result<(), Error> {
        self.close_calls.fetch_add(1, Ordering::SeqCst);
        client.closed.store(true, Ordering::SeqCst);
        client
            .connected_shares
            .lock()
            .expect("connected_shares lock")
            .clear();
        Ok(())
    }
}

#[test]
fn stat_size_only_populates_regular_files() {
    assert_eq!(Client::stat_size(EntryKind::File, 4096), Some(4096));
    assert_eq!(Client::stat_size(EntryKind::File, 0), Some(0));
    assert_eq!(Client::stat_size(EntryKind::Directory, 4096), None);
    assert_eq!(Client::stat_size(EntryKind::SymbolicLink, 4096), None);
    assert_eq!(Client::stat_size(EntryKind::Other, 4096), None);
    assert_eq!(Client::kind(FileAttributes::new()), EntryKind::File);
    assert_eq!(
        Client::kind(FileAttributes::new().with_directory(true)),
        EntryKind::Directory
    );
}

#[test]
fn remove_args_enforce_entry_kind_and_preserve_reparse_flag() {
    let dir = Client::remove_args(EntryKind::Directory);
    assert!(dir.options.directory_file());
    assert!(!dir.options.non_directory_file());
    assert!(dir.options.open_reparse_point());

    for kind in [EntryKind::File, EntryKind::SymbolicLink, EntryKind::Other] {
        let non_dir = Client::remove_args(kind);
        assert!(!non_dir.options.directory_file());
        assert!(non_dir.options.non_directory_file());
        assert!(non_dir.options.open_reparse_point());
    }
}

#[test]
fn smb_error_classification_separates_terminal_from_reconnectable_faults() {
    use ::smb::{Error as SmbError, Status, transport::TransportError};

    assert_eq!(
        classify_smb_error(&SmbError::ConnectionStopped),
        SmbFailureKind::RejectedBeforeExecution
    );
    assert_eq!(
        classify_smb_error(&SmbError::TransportError(TransportError::NotConnected)),
        SmbFailureKind::RejectedBeforeExecution
    );
    assert_eq!(
        classify_smb_error(&SmbError::UnexpectedMessageStatus(
            Status::U32_NETWORK_NAME_DELETED
        )),
        SmbFailureKind::RejectedBeforeExecution
    );
    assert_eq!(
        classify_smb_error(&SmbError::UnexpectedMessageStatus(
            Status::U32_USER_SESSION_DELETED
        )),
        SmbFailureKind::RejectedBeforeExecution
    );
    assert_eq!(
        classify_smb_error(&SmbError::UnexpectedMessageStatus(
            Status::U32_NETWORK_SESSION_EXPIRED
        )),
        SmbFailureKind::RejectedBeforeExecution
    );
    assert_eq!(
        classify_smb_error(&SmbError::IoError(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "reset"
        ))),
        SmbFailureKind::AmbiguousTransport
    );

    assert_eq!(
        classify_smb_error(&SmbError::UnexpectedMessageStatus(
            Status::U32_OBJECT_NAME_NOT_FOUND
        )),
        SmbFailureKind::Terminal
    );
    assert_eq!(
        classify_smb_error(&SmbError::UnexpectedMessageStatus(
            Status::U32_ACCESS_DENIED
        )),
        SmbFailureKind::Terminal
    );
    assert_eq!(
        classify_smb_error(&SmbError::UnexpectedMessageStatus(
            Status::U32_OBJECT_NAME_COLLISION
        )),
        SmbFailureKind::Terminal
    );
    assert_eq!(
        classify_smb_error(&SmbError::InvalidArgument("bad".to_owned())),
        SmbFailureKind::Terminal
    );

    assert!(SmbFailureKind::RejectedBeforeExecution.should_retry(RetryPolicy::NonIdempotentCreate));
    assert!(!SmbFailureKind::AmbiguousTransport.should_retry(RetryPolicy::NonIdempotentCreate));
    assert!(SmbFailureKind::AmbiguousTransport.should_retry(RetryPolicy::Idempotent));
    assert!(!SmbFailureKind::Terminal.should_retry(RetryPolicy::Idempotent));
    assert!(!SmbFailureKind::Terminal.should_rotate());
}

#[tokio::test]
async fn concurrent_share_connects_do_not_block_unrelated_shares_or_close() {
    let pool = Arc::new(SharePool::new(FakeBackend::new()));
    let (slow_entered, slow_release) = pool.backend.block_share("slow_share");
    let entered_wait = slow_entered.notified();

    let pool_slow = Arc::clone(&pool);
    let (slow_done_tx, mut slow_done_rx) = oneshot::channel();
    let slow_task = tokio::spawn(async move {
        let res = pool_slow.acquire_share("slow_share").await.map(|_| ());
        let _ = slow_done_tx.send(res);
    });

    entered_wait.await;

    // While `slow_share` is stalled in network I/O, connecting `fast_share` and `IPC$`
    // must complete immediately without blocking on a session-wide lock.
    let fast = tokio::time::timeout(Duration::from_secs(1), pool.acquire_share("fast_share"))
        .await
        .expect("fast_share must not stall behind slow_share")
        .expect("fast_share connects");
    assert_eq!(fast.generation_id, 0);
    assert!(!fast.used_cached);

    let ipc = tokio::time::timeout(Duration::from_secs(1), pool.acquire_share("IPC$"))
        .await
        .expect("IPC$ must not stall behind slow_share")
        .expect("IPC$ connects");
    assert_eq!(ipc.generation_id, 0);
    assert!(slow_done_rx.try_recv().is_err());

    // Closing the session must also not deadlock behind the stalled share connection.
    tokio::time::timeout(Duration::from_secs(1), pool.close())
        .await
        .expect("close must not block behind in-flight share connect")
        .expect("close succeeds");

    slow_release.notify_waiters();
    slow_task.await.expect("join slow task");
    let slow_result = slow_done_rx.await.expect("slow result");
    assert!(slow_result.is_err(), "connect completing after close fails");
}

#[tokio::test]
async fn terminal_not_found_error_never_retries_or_rotates_generation() {
    let pool = SharePool::new(FakeBackend::new());
    let initial = pool.acquire_share("docs").await.expect("initial connect");
    assert_eq!(initial.generation_id, 0);

    let op_calls = AtomicUsize::new(0);
    let result: Result<(), Error> = pool
        .execute_with_retry("docs", RetryPolicy::Idempotent, |handle, gen_id| {
            let calls = &op_calls;
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                assert_eq!(gen_id, 0);
                assert_eq!(handle.generation, 0);
                let err =
                    ::smb::Error::UnexpectedMessageStatus(::smb::Status::U32_OBJECT_NAME_NOT_FOUND);
                Err(ClassifiedError::protocol("SMB metadata open", err))
            }
        })
        .await;

    assert!(result.is_err());
    assert_eq!(
        op_calls.load(Ordering::SeqCst),
        1,
        "must not retry NOT_FOUND"
    );
    assert_eq!(pool.backend.connect_calls.load(Ordering::SeqCst), 1);
    assert_eq!(pool.backend.close_calls.load(Ordering::SeqCst), 0);
    let after = pool.acquire_share("docs").await.expect("still cached");
    assert_eq!(after.generation_id, 0);
    assert!(after.used_cached);
}

#[tokio::test]
async fn transport_disconnect_closes_dead_generation_and_retries_once_on_fresh_client() {
    let pool = SharePool::new(FakeBackend::new());
    let initial = pool.acquire_share("docs").await.expect("initial connect");
    let dead_handle = Arc::clone(&initial.client);
    assert_eq!(initial.generation_id, 0);

    let seen_generations = SyncMutex::new(Vec::new());
    let value = pool
        .execute_with_retry("docs", RetryPolicy::Idempotent, |handle, gen_id| {
            let seen = &seen_generations;
            async move {
                seen.lock().expect("seen").push((gen_id, handle.generation));
                if handle.generation == 0 {
                    let err = ::smb::Error::ConnectionStopped;
                    Err(ClassifiedError::protocol("SMB list open", err))
                } else {
                    Ok(42)
                }
            }
        })
        .await
        .expect("retry on fresh generation should succeed");

    assert_eq!(value, 42);
    assert_eq!(
        *seen_generations.lock().expect("seen"),
        vec![(0, 0), (1, 1)]
    );
    assert!(
        dead_handle.closed.load(Ordering::SeqCst),
        "stale client generation must be closed before retry"
    );
    assert_eq!(pool.backend.close_calls.load(Ordering::SeqCst), 1);
    assert_eq!(pool.backend.connect_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn non_idempotent_create_does_not_replay_on_ambiguous_transport_timeout() {
    let pool = SharePool::new(FakeBackend::new());
    let initial = pool.acquire_share("docs").await.expect("initial connect");
    let dead_handle = Arc::clone(&initial.client);

    let op_calls = AtomicUsize::new(0);
    let err = pool
        .execute_with_retry(
            "docs",
            RetryPolicy::NonIdempotentCreate,
            |_handle, _gen_id| {
                let calls = &op_calls;
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    let err = ::smb::Error::IoError(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "mid-flight timeout",
                    ));
                    Err::<(), _>(ClassifiedError::protocol("SMB mkdir", err))
                }
            },
        )
        .await
        .expect_err("ambiguous timeout on mkdir must fail without replaying");

    assert!(err.to_string().contains("mid-flight timeout"));
    assert_eq!(op_calls.load(Ordering::SeqCst), 1);
    assert!(
        dead_handle.closed.load(Ordering::SeqCst),
        "dead generation is still rotated for subsequent calls"
    );
    let next = pool.acquire_share("docs").await.expect("fresh gen");
    assert_eq!(next.generation_id, 1);
}

#[tokio::test]
async fn failed_reconnect_and_failed_retry_preserve_both_initial_and_recovery_errors() {
    // Case 1: Reconnect fails after initial transport drop.
    let pool = SharePool::new(FakeBackend::new());
    pool.acquire_share("docs").await.expect("initial connect");
    pool.backend.fail_generation_connect(1);

    let err = pool
        .execute_with_retry("docs", RetryPolicy::Idempotent, |_handle, _gen_id| async {
            let err = ::smb::Error::ConnectionStopped;
            Err::<(), _>(ClassifiedError::protocol("SMB list open", err))
        })
        .await
        .expect_err("reconnect failure must return combined error");
    let message = err.to_string();
    assert!(
        message.contains("SMB list open") && message.contains("Client connection is stopped"),
        "expected initial error in: {message}"
    );
    assert!(
        message.contains("reconnect refused on gen 1"),
        "expected reconnect error in: {message}"
    );

    // Case 2: Reconnect succeeds on generation 1, then the retried operation also fails.
    let pool = SharePool::new(FakeBackend::new());
    pool.acquire_share("docs").await.expect("initial connect");
    let err = pool
        .execute_with_retry(
            "docs",
            RetryPolicy::Idempotent,
            |handle, _gen_id| async move {
                if handle.generation == 0 {
                    let err = ::smb::Error::UnexpectedMessageStatus(
                        ::smb::Status::U32_NETWORK_NAME_DELETED,
                    );
                    Err::<(), _>(ClassifiedError::protocol("SMB stat initial", err))
                } else {
                    let err =
                        ::smb::Error::UnexpectedMessageStatus(::smb::Status::U32_ACCESS_DENIED);
                    Err::<(), _>(ClassifiedError::protocol("SMB stat retry", err))
                }
            },
        )
        .await
        .expect_err("retry failure must preserve both errors");
    let message = err.to_string();
    assert!(
        message.contains("SMB stat initial") && message.contains("Network Name Deleted"),
        "expected initial error in: {message}"
    );
    assert!(
        message.contains("SMB stat retry") && message.contains("Access Denied"),
        "expected retry error in: {message}"
    );
}

#[test]
fn smb_auth_status_maps_logon_errors_to_authentication() {
    use ::smb::{Error as SmbError, Status};

    assert!(matches!(
        map_smb_error(
            "SMB share connection",
            SmbError::UnexpectedMessageStatus(Status::U32_LOGON_FAILURE),
            true,
        ),
        Error::Authentication
    ));
    assert!(matches!(
        map_smb_error(
            "SMB share connection",
            SmbError::UnexpectedMessageStatus(0xC000_006A),
            true,
        ),
        Error::Authentication
    ));
    assert!(matches!(
        map_smb_error(
            "SMB share connection",
            SmbError::UnexpectedMessageStatus(Status::U32_USER_ACCOUNT_LOCKED_OUT),
            true,
        ),
        Error::Authentication
    ));
    assert!(matches!(
        map_smb_error(
            "SMB share connection",
            SmbError::UnexpectedMessageStatus(Status::U32_ACCESS_DENIED),
            true,
        ),
        Error::Authentication
    ));
    assert!(matches!(
        map_smb_error(
            "SMB stat",
            SmbError::UnexpectedMessageStatus(Status::U32_ACCESS_DENIED),
            false,
        ),
        Error::Protocol {
            operation: "SMB stat",
            ..
        }
    ));
    assert!(matches!(
        map_smb_error(
            "SMB share connection",
            SmbError::UnexpectedMessageStatus(Status::U32_BAD_NETWORK_NAME),
            true,
        ),
        Error::Protocol {
            operation: "SMB share connection",
            ..
        }
    ));
}

#[tokio::test]
async fn connect_completing_after_rotation_closes_stale_client_before_retrying() {
    let pool = Arc::new(SharePool::new(FakeBackend::new()));
    let (slow_entered, slow_release) = pool.backend.block_share("slow_share");
    let entered_wait = slow_entered.notified();

    let pool_slow = Arc::clone(&pool);
    let slow_task = tokio::spawn(async move { pool_slow.acquire_share("slow_share").await });

    entered_wait.await;
    // Rotate generation 0 -> 1 while `slow_share` is still connecting on generation 0.
    pool.rotate_generation(0).await;
    assert_eq!(pool.backend.close_calls.load(Ordering::SeqCst), 1);

    // Unblock generation 0's in-flight connect so it completes and retries on generation 1.
    *pool.backend.slow_share.lock().expect("slow_share lock") = None;
    slow_release.notify_waiters();

    let lease = slow_task
        .await
        .expect("join slow task")
        .expect("retries on generation 1");
    assert_eq!(lease.generation_id, 1);
    assert_eq!(
        pool.backend.close_calls.load(Ordering::SeqCst),
        2,
        "late connect on rotated generation must close stale client before retrying"
    );
}

#[tokio::test]
async fn initial_share_connect_respects_cancellation_and_timeout() {
    let pool = SharePool::new(FakeBackend::new());
    let (entered, _release) = pool.backend.block_share("slow_share");
    let entered_wait = entered.clone().notified_owned();
    let cancel = CancellationToken::new();

    let cancel_trigger = cancel.clone();
    let trigger = tokio::spawn(async move {
        entered_wait.await;
        cancel_trigger.cancel();
    });
    let cancelled = acquire_initial_share(&pool, "slow_share", &cancel, Duration::from_secs(5))
        .await
        .expect_err("cancelled connect fails");
    trigger.await.expect("join cancel trigger");
    assert!(matches!(cancelled, Error::Cancelled));

    let pool = SharePool::new(FakeBackend::new());
    let (_entered, _release) = pool.backend.block_share("slow_share");
    let timed_out = acquire_initial_share(
        &pool,
        "slow_share",
        &CancellationToken::new(),
        Duration::from_millis(10),
    )
    .await
    .expect_err("timed out connect fails");
    assert!(matches!(
        timed_out,
        Error::Protocol {
            operation: "SMB connection timeout",
            ..
        }
    ));
}
