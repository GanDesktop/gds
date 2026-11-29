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
