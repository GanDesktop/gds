use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{
    Arc, Condvar, Mutex, PoisonError,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use gds::app::Gds;
use gds::service::file_inspection::{ExternalProbeReport, SandboxError};
use gds::service::task_manager::Supervisor;
use tokio::sync::oneshot;
use zgui::prelude::*;
use zgui::reactive::{FrameWaker, Mounted, RwSignal, TestWaker, flush, install, set_frame_waker};

use super::{Probe, State};
use crate::entities::preferences::{Preferences, ThumbnailerCommands};

type BoxProbeFuture = Pin<Box<dyn Future<Output = ExternalProbeReport> + Send>>;

#[derive(Default)]
struct NotifyWaker {
    wakes: Mutex<u64>,
    notify: Condvar,
}

impl FrameWaker for NotifyWaker {
    fn wake(&self) {
        let mut wakes = self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
        *wakes += 1;
        self.notify.notify_all();
    }
}

impl NotifyWaker {
    fn wait_until(&self, timeout: Duration, mut settled: impl FnMut() -> bool) {
        let deadline = Instant::now() + timeout;
        loop {
            let seen = *self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
            let outcome = flush();
            if settled() {
                return;
            }
            if outcome.needs_another_frame {
                continue;
            }
            let mut wakes = self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
            while *wakes == seen {
                let remaining = deadline
                    .checked_duration_since(Instant::now())
                    .expect("UI frame waker timed out waiting for thumbnailer probe");
                let (guard, wait_result) = self
                    .notify
                    .wait_timeout(wakes, remaining)
                    .unwrap_or_else(PoisonError::into_inner);
                wakes = guard;
                assert!(
                    !wait_result.timed_out() || *wakes != seen,
                    "UI frame waker timed out waiting for thumbnailer probe"
                );
            }
        }
    }
}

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
fn changing_bwrap_command_cancels_stale_inflight_probe_and_ignores_unrelated_edits() {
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
        std::future::pending::<ExternalProbeReport>().await
    });

    let second_fut: BoxProbeFuture = Box::pin(async move {
        let _ = second_release_rx.await;
        let _ = second_done_tx.send(());
        ExternalProbeReport {
            discovered: Vec::new(),
            mime_count: 0,
            sandbox: Err(SandboxError::NotFound(PathBuf::from("/usr/bin/bwrap"))),
        }
    });

    let queue: Arc<Mutex<VecDeque<BoxProbeFuture>>> =
        Arc::new(Mutex::new(VecDeque::from([first_fut, second_fut])));
    let started_probe = Arc::clone(&started);
    let queue_probe = Arc::clone(&queue);

    let root = Mounted::new();
    root.with(|| {
        let _gds = Gds::install(supervisor.scope());
        let prefs = RwSignal::new_local(Preferences::default());
        let probe = Probe::new_with(prefs.read_only(), move |_cmds, _cancel| {
            started_probe.fetch_add(1, Ordering::SeqCst);
            queue_probe
                .lock()
                .expect("queue lock")
                .pop_front()
                .expect("queued probe future")
        });
        flush();
        assert_eq!(started.load(Ordering::SeqCst), 1);
        assert!(probe.checking_untracked(prefs.read_only()));

        supervisor
            .scope()
            .runtime_handle()
            .expect("supervisor runtime")
            .block_on(first_started_rx)
            .expect("first probe started");

        // Unrelated preference edits must NOT restart the probe.
        prefs.update(|p| p.files.show_hidden = !p.files.show_hidden);
        flush();
        assert_eq!(started.load(Ordering::SeqCst), 1);

        // Editing bwrap command cancels the stale probe and launches a new one.
        let custom = PathBuf::from("/usr/bin/bwrap");
        prefs.update(|p| p.thumbnailers.commands.bwrap = Some(custom.clone()));
        flush();
        assert_eq!(started.load(Ordering::SeqCst), 2);
        supervisor
            .scope()
            .runtime_handle()
            .expect("supervisor runtime")
            .block_on(first_dropped_rx)
            .expect("first probe cancelled and dropped");
        assert_eq!(dropped.load(Ordering::SeqCst), 1);

        let _ = second_release_tx.send(());
        supervisor
            .scope()
            .runtime_handle()
            .expect("supervisor runtime")
            .block_on(second_done_rx)
            .expect("second probe done");

        waker.wait_until(Duration::from_secs(5), || {
            !probe.checking_untracked(prefs.read_only())
        });
        assert_eq!(
            probe.state.get_untracked(),
            State::Done {
                commands: ThumbnailerCommands {
                    bwrap: Some(custom.clone()),
                },
                sandbox: Err(SandboxError::NotFound(custom)),
                discovered: Vec::new(),
                mime_count: 0,
            }
        );
        assert!(!probe.bwrap_ready_untracked(prefs.read_only()));
        // While use_bwrap is true on Linux and bwrap is missing, enabling is blocked.
        prefs.update(|p| p.thumbnailers.use_bwrap = true);
        assert!(!probe.can_enable_untracked(prefs.read_only()));
        // Explicitly opting out of bwrap unlocks enabling without restarting the probe.
        prefs.update(|p| p.thumbnailers.use_bwrap = false);
        flush();
        assert!(probe.can_enable_untracked(prefs.read_only()));
        assert_eq!(started.load(Ordering::SeqCst), 2);
    });
    root.unmount();
}

#[test]
fn format_summaries_hide_raw_mime_soup_and_bound_tooltips() {
    let _ = install();
    set_frame_waker(Arc::new(TestWaker::default()));
    let supervisor = Supervisor::new(false).expect("start test supervisor");

    let root = Mounted::new();
    root.with(|| {
        let app = Gds::install(supervisor.scope());
        app.i18n().install_catalog(
            crate::shared::i18n::prepare(gds::i18n::Language::Chinese).expect("Chinese catalog"),
        );

        Signal::derive_local(move || {
            assert_eq!(
                super::summarize_entry_formats(&["image/avif".into()]),
                "AVIF"
            );
            assert_eq!(
                super::summarize_entry_formats(&["image/heif".into(), "image/avif".into()]),
                "HEIF、AVIF"
            );
            assert_eq!(
                super::summarize_entry_formats(&["application/epub+zip".into()]),
                "EPUB"
            );

            let video_mimes: Vec<String> = vec![
                "video/mp4".into(),
                "video/webm".into(),
                "video/x-matroska".into(),
                "application/ogg".into(),
            ];
            let video_summary = super::summarize_entry_formats(&video_mimes);
            assert_eq!(video_summary, "视频 · 4 种格式");
            assert!(!video_summary.contains("video/"));

            let papers_mimes: Vec<String> = vec![
                "application/pdf".into(),
                "application/x-cbz".into(),
                "image/vnd.djvu".into(),
                "image/tiff".into(),
            ];
            let papers_summary = super::summarize_entry_formats(&papers_mimes);
            assert_eq!(papers_summary, "PDF、漫画、文档 · 4 种格式");
            assert!(!papers_summary.contains("application/"));

            let many_mimes: Vec<String> = (0..12).map(|i| format!("audio/fmt-{i}")).collect();
            let entry = gds::service::file_inspection::ThumbnailerInfo {
                id: "ffmpegthumbnailer-audio".into(),
                path: PathBuf::from("/usr/share/thumbnailers/ffmpegthumbnailer-audio.thumbnailer"),
                executable: PathBuf::from("/usr/bin/ffmpegthumbnailer"),
                mime_types: many_mimes,
                user_override: false,
            };
            let tooltip = super::format_entry_tooltip(&entry);
            assert_eq!(tooltip.lines().count(), 2);
            assert!(tooltip.contains("audio/fmt-0"));
            assert!(tooltip.contains("audio/fmt-4"));
            assert!(!tooltip.contains("audio/fmt-5"));
            assert!(tooltip.contains("12"));
        })
        .get_untracked();
    });
    root.unmount();
}

impl super::View {
    pub(crate) fn extensions_with_thumbnailer(
        mut self,
        entry: gds::service::file_inspection::ThumbnailerInfo,
    ) -> AnyView {
        let commands = self
            .preferences
            .with_untracked(|p| p.thumbnailers.commands.clone());
        self.thumbnailers = Probe {
            state: RwSignal::new_local(State::Done {
                commands,
                sandbox: Ok(PathBuf::from("/test/bwrap")),
                mime_count: entry.mime_types.len(),
                discovered: vec![entry],
            }),
            refresh: RwSignal::new_local(0),
            discovered_open: RwSignal::new_local(false),
        };
        self.page.set(super::super::Page::Extensions);
        self.content()
    }
}
