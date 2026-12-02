//! Debounced non-recursive directory watcher for sibling images and external edits.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use gds::service::task_manager::{Scope, Task};
use notify::{EventKind, RecursiveMode, Watcher as _};
use tokio::sync::mpsc;

const WATCH_DEBOUNCE: Duration = Duration::from_millis(180);
const MAX_BATCH_PATHS: usize = 64;

/// Active directory watcher stream tied to a task-manager [`Scope`].
///
/// Dropping this handle aborts the background debounce task and releases the OS watcher.
pub struct DirectoryWatch {
    rx: mpsc::Receiver<WatchBatch>,
    _task: Task<()>,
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
    fn record(&mut self, dir: &Path, event: notify::Event) {
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        if event.need_rescan()
            || event.paths.is_empty()
            || matches!(event.kind, EventKind::Any | EventKind::Other)
        {
            self.full = true;
            self.paths.clear();
            return;
        }
        for path in event.paths {
            if path == dir {
                self.full = true;
                self.paths.clear();
                return;
            }
            if !self.full {
                self.paths.insert(path);
                if self.paths.len() > MAX_BATCH_PATHS {
                    self.full = true;
                    self.paths.clear();
                    return;
                }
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
/// The underlying OS watcher stops automatically when `scope` is cancelled or dropped.
///
/// # Errors
/// Returns a `notify::Error` if the platform watcher cannot be initialized or cannot watch `dir`.
pub fn spawn_directory_watcher(
    dir: PathBuf,
    scope: &Scope,
) -> Result<DirectoryWatch, notify::Error> {
    let pending = Arc::new(Mutex::new(PendingChanges::default()));
    let (signal_tx, mut signal_rx) = mpsc::channel::<()>(1);
    let callback_pending = Arc::clone(&pending);
    let callback_dir = dir.clone();

    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        let should_notify = {
            let mut guard = callback_pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match result {
                Ok(event) => {
                    guard.record(&callback_dir, event);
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
    })?;
    watcher.watch(&dir, RecursiveMode::NonRecursive)?;

    let (batch_tx, batch_rx) = mpsc::channel::<WatchBatch>(4);
    let cancel = scope.token();
    let task = scope.spawn_named("Watch image directory", async move {
        // Keep the OS watcher alive for the task's lifetime.
        let _watcher = watcher;
        loop {
            enum WaitEvent {
                Cancelled,
                Signaled,
                Closed,
            }
            let event = tokio::select! {
                biased;
                () = cancel.cancelled() => WaitEvent::Cancelled,
                msg = signal_rx.recv() => if msg.is_some() { WaitEvent::Signaled } else { WaitEvent::Closed },
            };
            if !matches!(event, WaitEvent::Signaled) {
                break;
            }
            // Coalesce bursty editor/screenshot atomic-rename writes before reconciling.
            let deadline = tokio::time::Instant::now() + WATCH_DEBOUNCE;
            loop {
                enum DebounceEvent {
                    Cancelled,
                    Tick,
                    More,
                }
                let next = tokio::select! {
                    biased;
                    () = cancel.cancelled() => DebounceEvent::Cancelled,
                    () = tokio::time::sleep_until(deadline) => DebounceEvent::Tick,
                    msg = signal_rx.recv() => if msg.is_some() { DebounceEvent::More } else { DebounceEvent::Cancelled },
                };
                match next {
                    DebounceEvent::Cancelled => return,
                    DebounceEvent::Tick => break,
                    DebounceEvent::More => {}
                }
            }
            let batch = {
                let mut guard = pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.take()
            };
            if let Some(batch) = batch
                && batch_tx.send(batch).await.is_err()
            {
                break;
            }
        }
    });
    Ok(DirectoryWatch {
        rx: batch_rx,
        _task: task,
    })
}
