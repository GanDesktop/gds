use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[tokio::test]
async fn short_operation_cancels_before_delay_without_acquiring_inhibit() {
    let acquired = Arc::new(AtomicUsize::new(0));
    let closed = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = oneshot::channel();
    let release = InhibitRelease(Some(tx));

    let acq = Arc::clone(&acquired);
    let cls = Arc::clone(&closed);
    let handle = tokio::spawn(async move {
        hold_inhibit_after_with(
            Duration::from_secs(5),
            rx,
            CancellationToken::new(),
            INHIBIT_ACQUIRE_SETTLE_TIMEOUT,
            || async move {
                acq.fetch_add(1, Ordering::SeqCst);
                Some(())
            },
            |()| async move {
                cls.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await;
    });

    drop(release);
    handle.await.expect("inhibit task finishes");
    assert_eq!(acquired.load(Ordering::SeqCst), 0);
    assert_eq!(closed.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn long_operation_acquires_after_delay_and_closes_on_release() {
    let acquired = Arc::new(AtomicUsize::new(0));
    let closed = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = oneshot::channel();
    let release = InhibitRelease(Some(tx));
    let (acquired_tx, acquired_rx) = oneshot::channel();

    let acq = Arc::clone(&acquired);
    let cls = Arc::clone(&closed);
    let handle = tokio::spawn(async move {
        hold_inhibit_after_with(
            Duration::from_millis(10),
            rx,
            CancellationToken::new(),
            INHIBIT_ACQUIRE_SETTLE_TIMEOUT,
            || async move {
                acq.fetch_add(1, Ordering::SeqCst);
                let _ = acquired_tx.send(());
                Some(42u32)
            },
            |token| async move {
                assert_eq!(token, 42u32);
                cls.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await;
    });

    acquired_rx.await.expect("inhibit acquired after delay");
    assert_eq!(acquired.load(Ordering::SeqCst), 1);
    assert_eq!(closed.load(Ordering::SeqCst), 0);

    drop(release);
    handle.await.expect("inhibit task closes cleanly");
    assert_eq!(closed.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn scope_cancellation_closes_held_inhibit_without_dropping_release() {
    let closed = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = oneshot::channel();
    let _release = InhibitRelease(Some(tx));
    let cancel = CancellationToken::new();
    let (acquired_tx, acquired_rx) = oneshot::channel();

    let cls = Arc::clone(&closed);
    let task_cancel = cancel.clone();
    let handle = tokio::spawn(async move {
        hold_inhibit_after_with(
            Duration::ZERO,
            rx,
            task_cancel,
            INHIBIT_ACQUIRE_SETTLE_TIMEOUT,
            || async move {
                let _ = acquired_tx.send(());
                Some(9u32)
            },
            |token| async move {
                assert_eq!(token, 9u32);
                cls.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await;
    });

    acquired_rx.await.expect("inhibit acquired");
    assert_eq!(closed.load(Ordering::SeqCst), 0);

    cancel.cancel();
    handle.await.expect("inhibit task exits on scope cancel");
    assert_eq!(closed.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn release_during_in_flight_acquire_closes_settled_handle() {
    let closed = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = oneshot::channel();
    let release = InhibitRelease(Some(tx));
    let (started_tx, started_rx) = oneshot::channel();
    let (finish_tx, finish_rx) = oneshot::channel();

    let cls = Arc::clone(&closed);
    let handle = tokio::spawn(async move {
        hold_inhibit_after_with(
            Duration::ZERO,
            rx,
            CancellationToken::new(),
            Duration::from_secs(2),
            || async move {
                let _ = started_tx.send(());
                let _ = finish_rx.await;
                Some(7u32)
            },
            |token| async move {
                assert_eq!(token, 7u32);
                cls.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await;
    });

    started_rx.await.expect("acquire started");
    drop(release);
    tokio::task::yield_now().await;
    assert_eq!(closed.load(Ordering::SeqCst), 0);

    let _ = finish_tx.send(());
    handle
        .await
        .expect("inhibit task settles and closes handle");
    assert_eq!(closed.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancel_during_hung_acquire_exits_after_settle_timeout() {
    let closed = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = oneshot::channel();
    let _release = InhibitRelease(Some(tx));
    let cancel = CancellationToken::new();
    let (started_tx, started_rx) = oneshot::channel();

    let cls = Arc::clone(&closed);
    let task_cancel = cancel.clone();
    let handle = tokio::spawn(async move {
        hold_inhibit_after_with(
            Duration::ZERO,
            rx,
            task_cancel,
            Duration::from_millis(10),
            || async move {
                let _ = started_tx.send(());
                std::future::pending::<Option<()>>().await
            },
            |()| async move {
                cls.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await;
    });

    started_rx.await.expect("acquire started");
    cancel.cancel();
    handle.await.expect("inhibit task exits on settle timeout");
    assert_eq!(closed.load(Ordering::SeqCst), 0);
}
