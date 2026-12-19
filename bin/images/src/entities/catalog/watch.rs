//! Debounced non-recursive directory watcher for sibling images and external edits.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use gds::service::{
    desktop::watch::{WatchRequest, shared_hub},
    image::source::Format,
    task_manager::{Scope, Task},
};
use notify::{EventKind, RecursiveMode, event::ModifyKind};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::api::is_hidden_path;

const WATCH_DEBOUNCE: Duration = Duration::from_millis(180);
const MAX_BATCH_PATHS: usize = 64;

/// Active directory watcher stream tied to a task-manager [`Scope`].
///
/// Dropping this handle cancels the background debounce task and releases the OS watcher.
pub struct DirectoryWatch {
    rx: mpsc::Receiver<WatchBatch>,
    cancel: CancellationToken,
    _task: Task<()>,
}

impl Drop for DirectoryWatch {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl DirectoryWatch {
    pub async fn recv(&mut self) -> Option<WatchBatch> {
        self.rx.recv().await
    }
}

/// Coalesced filesystem change batch emitted by [`spawn_directory_watcher`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchBatch {
    FullRescan,
    Paths(Vec<PathBuf>),
}

#[derive(Default)]
struct PendingChanges {
    full: bool,
    paths: HashSet<PathBuf>,
}

impl PendingChanges {
    fn record(&mut self, watched_dir: &Path, event: notify::Event) {
        if self.full || matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        if event.need_rescan() || event.paths.is_empty() {
            self.full = true;
            self.paths.clear();
            return;
        }
        let is_dir_rescan_event = matches!(
            event.kind,
            EventKind::Create(_)
                | EventKind::Remove(_)
                | EventKind::Modify(ModifyKind::Name(_) | ModifyKind::Data(_) | ModifyKind::Any)
                | EventKind::Any
                | EventKind::Other
        );
        for path in event.paths {
            if path == watched_dir {
                if is_dir_rescan_event {
                    self.full = true;
                    self.paths.clear();
                    return;
                }
                continue;
            }
            if path.parent() != Some(watched_dir)
                || is_hidden_path(&path)
                || Format::from_path(&path).is_none()
            {
                continue;
            }
            self.paths.insert(path);
            if self.paths.len() > MAX_BATCH_PATHS {
                self.full = true;
                self.paths.clear();
                return;
            }
        }
    }

    fn take(&mut self) -> Option<WatchBatch> {
        if self.full {
            self.full = false;
            self.paths.clear();
            return Some(WatchBatch::FullRescan);
        }
        if self.paths.is_empty() {
            return None;
        }
        Some(WatchBatch::Paths(self.paths.drain().collect()))
    }
}

/// Spawns a non-recursive watcher on `dir` bound to `scope`.
///
/// The underlying OS watcher stops automatically when the returned [`DirectoryWatch`] is dropped
/// or when `scope` is cancelled or dropped.
///
/// # Errors
/// Returns a `notify::Error` if the platform watcher cannot be initialized or cannot watch `dir`.
pub fn spawn_directory_watcher(
    dir: PathBuf,
    active_file: Option<PathBuf>,
    scope: &Scope,
) -> Result<DirectoryWatch, notify::Error> {
    let pending = Arc::new(Mutex::new(PendingChanges::default()));
    let (signal_tx, signal_rx) = mpsc::channel::<()>(1);
    let callback_pending = Arc::clone(&pending);
    let callback_dir = dir.clone();

    let mut subscription =
        shared_hub().subscribe(move |result: Result<&notify::Event, &notify::Error>| {
            let should_notify = {
                let mut guard = callback_pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match result {
                    Ok(event) => {
                        guard.record(&callback_dir, event.clone());
                        guard.full || !guard.paths.is_empty()
                    }
                    Err(_) => {
                        guard.full = true;
                        guard.paths.clear();
                        true
                    }
                }
            };
            if should_notify {
                let _ = signal_tx.try_send(());
            }
        });
    #[cfg_attr(
        not(any(
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly",
        )),
        allow(unused_mut)
    )]
    let mut requests = vec![WatchRequest {
        path: dir.clone(),
        mode: RecursiveMode::NonRecursive,
        required: true,
    }];
    #[cfg(any(
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    ))]
    if let Some(file) = active_file.as_deref()
        && file.parent() == Some(dir.as_path())
    {
        // On kqueue platforms, a non-recursive directory watch detects child create/unlink/rename
        // via directory Vnode::Write, but not in-place edits to an already-open file.
        requests.push(WatchRequest {
            path: file.to_path_buf(),
            mode: RecursiveMode::NonRecursive,
            required: false,
        });
    }
    #[cfg(not(any(
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    )))]
    let _ = active_file;
    subscription.replace_watches(requests)?;

    let (batch_tx, batch_rx) = mpsc::channel::<WatchBatch>(4);
    let cancel = scope.token().child_token();
    let task_cancel = cancel.clone();
    let task = scope.spawn_named("Watch image directory", async move {
        // Keep the watch subscription alive for the task's lifetime.
        let _subscription = subscription;
        run_watch_loop(pending, signal_rx, batch_tx, task_cancel, WATCH_DEBOUNCE).await;
    });
    Ok(DirectoryWatch {
        rx: batch_rx,
        cancel,
        _task: task,
    })
}

async fn run_watch_loop(
    pending: Arc<Mutex<PendingChanges>>,
    mut signal_rx: mpsc::Receiver<()>,
    batch_tx: mpsc::Sender<WatchBatch>,
    cancel: CancellationToken,
    debounce: Duration,
) {
    loop {
        enum WaitEvent {
            Stop,
            Signaled,
        }
        let event = tokio::select! {
            biased;
            () = cancel.cancelled() => WaitEvent::Stop,
            () = batch_tx.closed() => WaitEvent::Stop,
            msg = signal_rx.recv() => if msg.is_some() { WaitEvent::Signaled } else { WaitEvent::Stop },
        };
        if matches!(event, WaitEvent::Stop) {
            break;
        }
        // Coalesce bursty editor/screenshot atomic-rename writes before reconciling.
        let debounced = tokio::select! {
            biased;
            () = cancel.cancelled() => false,
            () = batch_tx.closed() => false,
            () = tokio::time::sleep(debounce) => true,
        };
        if !debounced {
            break;
        }
        while signal_rx.try_recv().is_ok() {}
        let batch = {
            let mut guard = pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.take()
        };
        if let Some(batch) = batch {
            let sent = tokio::select! {
                biased;
                () = cancel.cancelled() => false,
                () = batch_tx.closed() => false,
                result = batch_tx.send(batch) => result.is_ok(),
            };
            if !sent {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{
        AccessKind, CreateKind, DataChange, Flag, MetadataKind, RemoveKind, RenameMode,
    };

    #[test]
    fn pending_changes_filters_non_images_hidden_files_and_subdirectories() {
        let dir = Path::new("/tmp/watched");
        let mut pending = PendingChanges::default();

        // Access events, non-image churn, dotfiles, subdirectories, and dir metadata bumps are ignored.
        pending.record(
            dir,
            notify::Event::new(EventKind::Access(AccessKind::Any)).add_path(dir.join("a.png")),
        );
        pending.record(
            dir,
            notify::Event::new(EventKind::Create(CreateKind::File))
                .add_path(dir.join("download.crdownload"))
                .add_path(dir.join("temp.part"))
                .add_path(dir.join("notes.txt"))
                .add_path(dir.join(".hidden.png"))
                .add_path(dir.join("nested").join("deep.png")),
        );
        pending.record(
            dir,
            notify::Event::new(EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)))
                .add_path(dir.to_path_buf()),
        );
        assert_eq!(pending.take(), None);

        // Atomic rename from hidden temp file to recognized image records only the image path.
        pending.record(
            dir,
            notify::Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                .add_path(dir.join(".atomic.tmp"))
                .add_path(dir.join("shot.png")),
        );
        assert_eq!(
            pending.take(),
            Some(WatchBatch::Paths(vec![dir.join("shot.png")]))
        );

        // Directory-level data modification (e.g. kqueue Vnode::Write on child add/unlink) rescans.
        pending.record(
            dir,
            notify::Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Any)))
                .add_path(dir.to_path_buf()),
        );
        assert_eq!(pending.take(), Some(WatchBatch::FullRescan));

        // Directory-level removal triggers FullRescan, and subsequent paths short-circuit cleanly.
        pending.record(
            dir,
            notify::Event::new(EventKind::Remove(RemoveKind::Folder)).add_path(dir.to_path_buf()),
        );
        pending.record(
            dir,
            notify::Event::new(EventKind::Create(CreateKind::File)).add_path(dir.join("late.png")),
        );
        assert!(pending.paths.is_empty());
        assert_eq!(pending.take(), Some(WatchBatch::FullRescan));

        // Explicit rescan flag escalates to FullRescan.
        pending.record(
            dir,
            notify::Event::new(EventKind::Create(CreateKind::File))
                .add_path(dir.join("one.png"))
                .set_flag(Flag::Rescan),
        );
        assert_eq!(pending.take(), Some(WatchBatch::FullRescan));

        // Overflowing MAX_BATCH_PATHS escalates to FullRescan.
        for idx in 0..=MAX_BATCH_PATHS {
            pending.record(
                dir,
                notify::Event::new(EventKind::Create(CreateKind::File))
                    .add_path(dir.join(format!("img_{idx}.png"))),
            );
        }
        assert_eq!(pending.take(), Some(WatchBatch::FullRescan));
    }

    #[tokio::test]
    async fn watch_loop_coalesces_bursts_into_single_batch() {
        let dir = PathBuf::from("/tmp/watch-coalesce");
        let pending = Arc::new(Mutex::new(PendingChanges::default()));
        let (signal_tx, signal_rx) = mpsc::channel::<()>(1);
        let (batch_tx, mut batch_rx) = mpsc::channel::<WatchBatch>(4);
        let cancel = CancellationToken::new();

        let root = Scope::with_handle(tokio::runtime::Handle::current(), false);
        let task_pending = Arc::clone(&pending);
        let task_cancel = cancel.clone();
        let task = root.spawn(run_watch_loop(
            task_pending,
            signal_rx,
            batch_tx,
            task_cancel,
            Duration::from_millis(30),
        ));

        for name in ["a.png", "b.jpg", "ignored.part", "c.webp"] {
            {
                let mut guard = pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.record(
                    &dir,
                    notify::Event::new(EventKind::Create(CreateKind::File))
                        .add_path(dir.join(name)),
                );
            }
            let _ = signal_tx.try_send(());
        }

        let batch = tokio::time::timeout(Duration::from_secs(1), batch_rx.recv())
            .await
            .expect("coalesced batch timeout")
            .expect("coalesced batch");
        let WatchBatch::Paths(mut paths) = batch else {
            panic!("expected coalesced Paths batch");
        };
        paths.sort();
        assert_eq!(
            paths,
            vec![dir.join("a.png"), dir.join("b.jpg"), dir.join("c.webp")]
        );

        // No redundant second batch arrives after draining signals during debounce.
        assert!(
            tokio::time::timeout(Duration::from_millis(80), batch_rx.recv())
                .await
                .is_err()
        );

        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("watch task exit timeout")
            .expect("watch task ok");
        root.shutdown().await;
    }

    #[tokio::test]
    async fn drop_cancels_watcher_and_full_channel_shutdown_never_hangs() {
        // 1. Full batch channel unblocks immediately on cancellation even while receiver stays alive.
        let dir = PathBuf::from("/tmp/watch-full");
        let pending = Arc::new(Mutex::new(PendingChanges::default()));
        let (signal_tx, signal_rx) = mpsc::channel::<()>(1);
        let (batch_tx, _keep_rx_alive) = mpsc::channel::<WatchBatch>(1);
        batch_tx
            .try_send(WatchBatch::FullRescan)
            .expect("prefill channel to capacity");

        let root = Scope::with_handle(tokio::runtime::Handle::current(), false);
        let cancel = root.token().child_token();
        let task_pending = Arc::clone(&pending);
        let task_cancel = cancel.clone();
        let task = root.spawn(run_watch_loop(
            task_pending,
            signal_rx,
            batch_tx,
            task_cancel,
            Duration::from_millis(10),
        ));

        {
            let mut guard = pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.record(
                &dir,
                notify::Event::new(EventKind::Create(CreateKind::File))
                    .add_path(dir.join("blocked.png")),
            );
        }
        let _ = signal_tx.try_send(());
        // Wait past debounce so the loop is parked inside `batch_tx.send(batch)`.
        tokio::time::sleep(Duration::from_millis(40)).await;

        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("full-channel task exit must not hang")
            .expect("watch task ok");
        root.shutdown().await;

        // 2. Dropping `DirectoryWatch` cancels its task without cancelling the parent scope.
        let tmp = tempfile::tempdir().expect("tempdir");
        let watch_root = Scope::with_handle(tokio::runtime::Handle::current(), false);
        let watch = spawn_directory_watcher(tmp.path().to_path_buf(), None, &watch_root)
            .expect("spawn directory watcher");
        let watch_token = watch.cancel.clone();
        drop(watch);
        assert!(watch_token.is_cancelled());
        assert!(!watch_root.token().is_cancelled());
        tokio::time::timeout(Duration::from_secs(1), watch_root.shutdown())
            .await
            .expect("watcher scope shutdown");
    }
}
