use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use std::time::Duration;

use gds::app::Gds;
use gds::service::task_manager::Supervisor;
use tokio::sync::oneshot;
use zgui::prelude::*;
use zgui::reactive::{FrameWaker, Mounted, RwSignal, flush, install, set_frame_waker};

use super::Probe;
use crate::entities::preferences::Preferences;
use crate::widgets::settings::ui::probe::{NotifyWaker, ProbeState};

type BoxProbeFuture = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

struct DropSignal {
    dropped: Arc<AtomicUsize>,
    tx: Option<oneshot::Sender<()>>,
}

impl Drop for DropSignal {
    fn drop(&mut self) {
        self.dropped.fetch_add(1, Ordering::SeqCst);
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(());
        }
    }
}

#[test]
fn changing_tag_commands_cancels_stale_inflight_probe_and_ignores_unrelated_edits() {
    let _ = install();
    let waker = Arc::new(NotifyWaker::default());
    set_frame_waker(Arc::clone(&waker) as Arc<dyn FrameWaker>);
    let supervisor = Supervisor::new(false).expect("start test supervisor");

    let started = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicUsize::new(0));
    let (first_started_tx, first_started_rx) = oneshot::channel();
    let (first_dropped_tx, first_dropped_rx) = oneshot::channel();
    let (second_release_tx, second_release_rx) = oneshot::channel::<()>();
    let (second_done_tx, second_done_rx) = oneshot::channel();

    let dropped_first = Arc::clone(&dropped);
    let first_fut: BoxProbeFuture = Box::pin(async move {
        let _guard = DropSignal {
            dropped: dropped_first,
            tx: Some(first_dropped_tx),
        };
        let _ = first_started_tx.send(());
        std::future::pending::<Result<(), String>>().await
    });

    let second_fut: BoxProbeFuture = Box::pin(async move {
        let _ = second_release_rx.await;
        let _ = second_done_tx.send(());
        Ok(())
    });

    let queue: Arc<Mutex<VecDeque<BoxProbeFuture>>> =
        Arc::new(Mutex::new(VecDeque::from([first_fut, second_fut])));
    let started_probe = Arc::clone(&started);
    let queue_probe = Arc::clone(&queue);

    let root = Mounted::new();
    root.with(|| {
        let _gds = Gds::install(supervisor.scope());
        let prefs = RwSignal::new_local(Preferences::default());
        let probe = Probe::new_with(prefs.read_only(), move |_cmds| {
            started_probe.fetch_add(1, Ordering::SeqCst);
            queue_probe
                .lock()
                .expect("probe queue")
                .pop_front()
                .expect("scheduled probe future")
        });

        flush();
        assert_eq!(started.load(Ordering::SeqCst), 0);
        assert_eq!(probe.state_untracked(), ProbeState::Idle);
        assert!(!probe.checking_untracked(prefs.read_only()));

        probe.activate();
        flush();
        supervisor
            .block_on(first_started_rx)
            .expect("supervisor active")
            .expect("first probe started");
        assert_eq!(started.load(Ordering::SeqCst), 1);
        assert!(probe.checking_untracked(prefs.read_only()));

        // Unrelated preference edits MUST NOT restart the tag backend probe.
        prefs.update(|p| p.appearance.rounded_corners = true);
        flush();
        assert_eq!(started.load(Ordering::SeqCst), 1);

        // Editing `tags.commands` MUST cancel the first in-flight probe immediately.
        prefs.update(|p| {
            p.tags.commands.control = Some(PathBuf::from("/usr/bin/balooctl6"));
        });
        flush();

        supervisor
            .block_on(first_dropped_rx)
            .expect("supervisor active")
            .expect("first probe cancelled and dropped");
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        assert_eq!(started.load(Ordering::SeqCst), 2);

        second_release_tx.send(()).expect("release second probe");
        supervisor
            .block_on(second_done_rx)
            .expect("supervisor active")
            .expect("second probe finished");
        waker.wait_until(Duration::from_secs(5), || {
            !probe.checking_untracked(prefs.read_only())
        });

        let expected_cmds = prefs.with_untracked(|p| p.tags.commands.clone());
        assert_eq!(
            probe.state_untracked(),
            ProbeState::Done {
                key: expected_cmds,
                value: Ok(()),
            }
        );
        assert!(probe.ready_untracked(prefs.read_only()));
    });
    root.unmount();
    supervisor.shutdown();
}
