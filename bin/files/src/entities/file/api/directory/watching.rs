//! Filesystem observation and snapshot reconciliation, independent of a window.
mod changes;
pub(crate) use changes::Changes;
pub use changes::{DEFAULT_WATCH_DEBOUNCE_MS, DEFAULT_WATCH_INCREMENTAL_LIMIT};
use gds::service::desktop::watch::{WatchRequest, WatchSubscription, shared_hub};
use notify::{EventKind, RecursiveMode};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;

pub(crate) struct Watching {
    _subscription: WatchSubscription,
    events: mpsc::Receiver<()>,
    pending: Arc<Mutex<Changes>>,
}

impl Watching {
    /// # Errors
    /// Reports failures creating or installing the filesystem watch.
    pub(crate) fn with_limit(path: &Path, incremental_limit: usize) -> notify::Result<Self> {
        let (sender, events) = mpsc::channel(1);
        let pending = Arc::new(Mutex::new(Changes::with_limit(incremental_limit)));
        let subscription = Self::subscribe(path, sender, pending.clone())?;
        Ok(Self {
            _subscription: subscription,
            events,
            pending,
        })
    }

    pub(crate) async fn changed(&mut self) -> bool {
        self.events.recv().await.is_some()
    }

    pub(crate) fn take_changes(&mut self) -> Changes {
        while self.events.try_recv().is_ok() {}
        let mut pending = self.pending.lock().expect("watch changes lock");
        let limit = pending.max_paths;
        std::mem::replace(&mut *pending, Changes::with_limit(limit))
    }

    fn subscribe(
        path: &Path,
        sender: mpsc::Sender<()>,
        pending: Arc<Mutex<Changes>>,
    ) -> notify::Result<WatchSubscription> {
        let mut subscription =
            shared_hub().subscribe(move |event: Result<&notify::Event, &notify::Error>| {
                match event {
                    Ok(event) if !matches!(event.kind, EventKind::Access(_)) => {
                        pending
                            .lock()
                            .expect("watch changes lock")
                            .push(event.clone());
                    }
                    Err(error) => {
                        tracing::warn!(%error, "directory watch failed; requesting rescan");
                        pending.lock().expect("watch changes lock").rescan();
                    }
                    _ => return,
                }
                let _ = sender.try_send(());
            });
        subscription.replace_watches(vec![WatchRequest {
            path: path.to_path_buf(),
            mode: RecursiveMode::NonRecursive,
            required: true,
        }])?;
        Ok(subscription)
    }
}
