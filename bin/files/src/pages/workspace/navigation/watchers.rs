//! Debounced directory, Recent Files, and Trash watchers for workspace tabs.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use gds::service::task_manager::Scope;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use zgui::reactive::spawn_local;

use super::super::{
    projection::rows::{self, Rows},
    state::model::{Contents, Tab},
};
use super::{enrichment::EnrichmentRunner, tabs::Navigator};
use crate::{
    entities::{file::directory, location::Location},
    features::file_operations::recycle,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DirectoryWatchOutcome {
    Applied,
    NoChange,
    RefreshTab,
    IgnoreStale,
}

pub(super) fn apply_directory_watch_reconcile(
    tab: &mut Tab,
    generation: u64,
    revision: u64,
    result: Result<Result<Option<Arc<directory::DirectorySnapshot>>, directory::Error>, ()>,
) -> DirectoryWatchOutcome {
    if !tab.is_watch_current(generation) {
        return DirectoryWatchOutcome::IgnoreStale;
    }
    match result {
        Ok(Ok(Some(updated))) => {
            if tab.navigation.update_directory(revision, updated) {
                // Invalidate completed/in-flight enrichment coverage for this revision so newly
                // added or modified entries are probed while unchanged entries reuse their probes.
                tab.enrichment = None;
                DirectoryWatchOutcome::Applied
            } else {
                DirectoryWatchOutcome::NoChange
            }
        }
        Ok(Ok(None)) => DirectoryWatchOutcome::NoChange,
        Ok(Err(error)) if error.is_cancelled() => DirectoryWatchOutcome::NoChange,
        Ok(Err(_)) | Err(()) => DirectoryWatchOutcome::RefreshTab,
    }
}

pub(super) fn should_refresh_collection_watch(
    tab: &Tab,
    generation: u64,
    expected: &Location,
) -> bool {
    tab.is_watch_current(generation) && tab.navigation.location() == expected
}

async fn run_debounced_watch_loop(
    cancel: CancellationToken,
    mut raw_rx: mpsc::Receiver<()>,
    debounce: Duration,
    mut on_batch: impl FnMut() -> bool,
) {
    enum WaitEvent {
        Cancelled,
        Changed,
        Closed,
    }
    enum DebounceEvent {
        Cancelled,
        Elapsed,
        Changed,
        Closed,
    }
    loop {
        let wait = tokio::select! {
            () = cancel.cancelled() => WaitEvent::Cancelled,
            event = raw_rx.recv() => match event {
                Some(()) => WaitEvent::Changed,
                None => WaitEvent::Closed,
            },
        };
        match wait {
            WaitEvent::Cancelled | WaitEvent::Closed => return,
            WaitEvent::Changed => {}
        }

        let deadline = tokio::time::Instant::now() + debounce;
        loop {
            let event = tokio::select! {
                () = cancel.cancelled() => DebounceEvent::Cancelled,
                () = tokio::time::sleep_until(deadline) => DebounceEvent::Elapsed,
                item = raw_rx.recv() => match item {
                    Some(()) => DebounceEvent::Changed,
                    None => DebounceEvent::Closed,
                },
            };
            match event {
                DebounceEvent::Cancelled | DebounceEvent::Closed => return,
                DebounceEvent::Elapsed => break,
                DebounceEvent::Changed => {}
            }
        }

        if !on_batch() {
            return;
        }
    }
}

impl Navigator<'_> {
    pub(super) fn start_watch(&self, id: u64) {
        let watch_prefs = self.0.services().preferences.snapshot().files.watching;
        let setup = {
            let mut state = self.0.0.state.borrow_mut();
            let Some(tab) = state.tab_by_id(id) else {
                return;
            };
            if !matches!(tab.contents, Contents::Directory) || tab.navigation.is_loading() {
                tab.clear_watch();
                None
            } else if let Some(path) = tab.navigation.path().map(Path::to_path_buf) {
                let owner = self.0.services().tasks.named_child("Watch directory");
                let scope = (*owner).clone();
                let cancel = owner.token();
                let generation = tab.set_watch(owner);
                Some((path, scope, cancel, generation))
            } else {
                tab.clear_watch();
                None
            }
        };
        let Some((path, scope, cancel, generation)) = setup else {
            rows::clear_place_entries(self.0, id);
            return;
        };

        let (tx, mut rx) = mpsc::unbounded_channel();
        let debounce = Duration::from_millis(watch_prefs.debounce_ms);
        let incremental_limit = watch_prefs.incremental_limit;
        drop(scope.spawn_named("Directory watcher", async move {
            let Ok(mut watching) = directory::Watching::with_limit(&path, incremental_limit) else {
                return;
            };
            enum WaitEvent {
                Cancelled,
                Changed,
                Closed,
            }
            enum DebounceEvent {
                Cancelled,
                Elapsed,
                Changed,
                Closed,
            }
            loop {
                let wait = tokio::select! {
                    () = cancel.cancelled() => WaitEvent::Cancelled,
                    alive = watching.changed() => {
                        if alive { WaitEvent::Changed } else { WaitEvent::Closed }
                    }
                };
                match wait {
                    WaitEvent::Cancelled | WaitEvent::Closed => return,
                    WaitEvent::Changed => {}
                }
                if !debounce.is_zero() {
                    let deadline = tokio::time::Instant::now() + debounce;
                    loop {
                        let event = tokio::select! {
                            () = cancel.cancelled() => DebounceEvent::Cancelled,
                            () = tokio::time::sleep_until(deadline) => DebounceEvent::Elapsed,
                            alive = watching.changed() => {
                                if alive { DebounceEvent::Changed } else { DebounceEvent::Closed }
                            }
                        };
                        match event {
                            DebounceEvent::Cancelled | DebounceEvent::Closed => return,
                            DebounceEvent::Elapsed => break,
                            DebounceEvent::Changed => {}
                        }
                    }
                }
                let changes = watching.take_changes();
                if tx.send(changes).is_err() {
                    return;
                }
            }
        }));

        let weak = self.0.downgrade();
        let blocking_scope = scope;
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                while let Some(changes) = rx.recv().await {
                    let Some(ctx) = weak.upgrade() else {
                        break;
                    };
                    let target = ctx.read_untracked(|state| {
                        let tab = state.tabs.by_id(id)?;
                        if !tab.is_watch_current(generation)
                            || !matches!(tab.contents, Contents::Directory)
                        {
                            return None;
                        }
                        tab.navigation.directory_revision_snapshot()
                    });
                    let Some((revision, snapshot)) = target else {
                        let still_current = ctx.read_untracked(|state| {
                            state
                                .tabs
                                .by_id(id)
                                .is_some_and(|tab| tab.is_watch_current(generation))
                        });
                        if !still_current {
                            break;
                        }
                        continue;
                    };
                    let cancel = blocking_scope.token();
                    let result = blocking_scope
                        .spawn_blocking_named("Reconcile directory changes", move || {
                            changes.apply_shared(&snapshot, &cancel)
                        })
                        .await;
                    let Some(ctx) = weak.upgrade() else {
                        break;
                    };
                    let outcome = {
                        let mut state = ctx.0.state.borrow_mut();
                        let Some(tab) = state.tab_by_id(id) else {
                            break;
                        };
                        apply_directory_watch_reconcile(
                            tab,
                            generation,
                            revision,
                            result.map_err(|_| ()),
                        )
                    };
                    match outcome {
                        DirectoryWatchOutcome::Applied => {
                            rows::invalidate_sort_cache(&ctx, id);
                            Rows(&ctx).reproject(id);
                            EnrichmentRunner(&ctx).enrich_directory(id);
                        }
                        DirectoryWatchOutcome::NoChange => {}
                        DirectoryWatchOutcome::RefreshTab => {
                            Navigator(&ctx).refresh_tab(id);
                        }
                        DirectoryWatchOutcome::IgnoreStale => break,
                    }
                }
            }));
        });
    }

    pub(super) fn clear_watch(&self, id: u64) {
        if let Some(tab) = self.0.0.state.borrow_mut().tab_by_id(id) {
            tab.clear_watch();
        }
        rows::clear_place_entries(self.0, id);
    }

    fn start_collection_watch(
        &self,
        id: u64,
        expected: Location,
        child_name: &'static str,
        spawn_watcher: impl FnOnce(Scope, CancellationToken, mpsc::UnboundedSender<()>, &Tab),
    ) {
        self.start_collection_watch_with(id, expected, child_name, spawn_watcher, |ctx, id| {
            Navigator(ctx).refresh_tab(id);
        });
    }

    fn start_collection_watch_with(
        &self,
        id: u64,
        expected: Location,
        child_name: &'static str,
        spawn_watcher: impl FnOnce(Scope, CancellationToken, mpsc::UnboundedSender<()>, &Tab),
        on_refresh: impl Fn(&super::super::state::context::Context, u64) + 'static,
    ) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let generation = {
            let mut state = self.0.0.state.borrow_mut();
            let Some(tab) = state.tab_by_id(id) else {
                return;
            };
            if tab.navigation.location() != &expected || tab.navigation.is_loading() {
                return;
            }
            let owner = self.0.services().tasks.named_child(child_name);
            let scope = (*owner).clone();
            let cancel = owner.token();
            let generation = tab.set_watch(owner);
            spawn_watcher(scope, cancel, tx, tab);
            generation
        };
        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                while rx.recv().await.is_some() {
                    let Some(ctx) = weak.upgrade() else {
                        break;
                    };
                    let should_refresh = ctx.read_untracked(|state| {
                        state.tabs.by_id(id).is_some_and(|tab| {
                            should_refresh_collection_watch(tab, generation, &expected)
                        })
                    });
                    if should_refresh {
                        on_refresh(&ctx, id);
                    } else {
                        break;
                    }
                }
            }));
        });
    }

    pub(super) fn start_archive_watch(
        &self,
        id: u64,
        address: gds::service::archive::ArchiveAddress,
    ) {
        let watch_path = address.archive_path().to_path_buf();
        let invalidate_path = watch_path.clone();
        self.start_collection_watch_with(
            id,
            Location::Archive(address),
            "Watch archive file",
            move |scope, cancel, tx, _tab| {
                drop(scope.spawn_named("Archive file watcher", async move {
                    let (raw_tx, raw_rx) = mpsc::channel(4);
                    let mut sources = gds::service::desktop::watch::Sources::new(raw_tx);
                    if sources.set_paths(vec![watch_path]).is_err() {
                        return;
                    }
                    run_debounced_watch_loop(cancel, raw_rx, Duration::from_millis(250), || {
                        let _ = sources.refresh();
                        tx.send(()).is_ok()
                    })
                    .await;
                }));
            },
            move |ctx, id| {
                ctx.services().archives.invalidate(&invalidate_path);
                Navigator(ctx).refresh_tab(id);
            },
        );
    }

    pub(super) fn start_recent_watch(&self, id: u64) {
        let Some(xbel_path) = gds::service::desktop::recent_files::default_path() else {
            return;
        };
        self.start_collection_watch(
            id,
            Location::Recent,
            "Watch recently-used.xbel",
            move |scope, cancel, tx, _tab| {
                drop(scope.spawn_named("Recent files watcher", async move {
                    let (raw_tx, raw_rx) = mpsc::channel(4);
                    let mut sources = gds::service::desktop::watch::Sources::new(raw_tx);
                    if sources.set_paths(vec![xbel_path]).is_err() {
                        return;
                    }
                    run_debounced_watch_loop(cancel, raw_rx, Duration::from_millis(250), || {
                        let _ = sources.refresh();
                        tx.send(()).is_ok()
                    })
                    .await;
                }));
            },
        );
    }

    pub(super) fn start_trash_watch(&self, id: u64) {
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        {
            let _ = id;
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            if !recycle::supported() {
                return;
            }
            self.start_collection_watch(
                id,
                Location::Trash,
                "Watch Trash",
                |scope, cancel, tx, tab| {
                    let extra_dirs: Vec<PathBuf> = match &tab.contents {
                        Contents::Trash(entries) => entries
                            .iter()
                            .filter_map(|entry| entry.info_directory().map(Path::to_path_buf))
                            .collect(),
                        _ => Vec::new(),
                    };
                    let blocking_scope = scope.clone();
                    drop(scope.spawn_named("Trash watcher", async move {
                        let Ok(mut dirs) = blocking_scope
                            .spawn_blocking_named(
                                "Discover Trash watch directories",
                                recycle::watch_directories,
                            )
                            .await
                        else {
                            return;
                        };
                        for dir in extra_dirs {
                            if !dirs.contains(&dir) {
                                dirs.push(dir);
                            }
                        }
                        if dirs.is_empty() || cancel.is_cancelled() {
                            return;
                        }
                        let (raw_tx, raw_rx) = mpsc::channel(4);
                        let mut watch = recycle::TrashWatch::new(raw_tx);
                        if let Err(error) = watch.set_directories(dirs) {
                            tracing::debug!(%error, "Unable to start Trash watcher");
                            return;
                        }
                        run_debounced_watch_loop(
                            cancel,
                            raw_rx,
                            Duration::from_millis(250),
                            || {
                                let _ = watch.refresh();
                                tx.send(()).is_ok()
                            },
                        )
                        .await;
                    }));
                },
            );
        }
    }
}
