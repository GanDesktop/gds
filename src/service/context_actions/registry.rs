//! Process-wide live-reloading registry for native context-menu actions and scripts.

use std::{
    sync::{Arc, RwLock},
    time::Duration,
};

use tokio::sync::{mpsc, watch};

use crate::service::{
    desktop::watch::Sources,
    task_manager::{Owner as TaskOwner, Scope},
};

use super::loader::{Catalog, ConfigDiagnostic, SearchDirs, load_from_dirs};

const WATCH_DEBOUNCE: Duration = Duration::from_millis(150);

/// Revision notification emitted whenever the catalog reloads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogUpdate {
    pub revision: u64,
    pub diagnostics: Vec<ConfigDiagnostic>,
}

struct RegistryInner {
    catalog: RwLock<Arc<Catalog>>,
    updates: watch::Sender<CatalogUpdate>,
    _task_owner: TaskOwner,
}

/// Shared, cheaply cloneable handle to the active context-menu action catalog.
///
/// Scans configuration directories asynchronously on `Scope`'s blocking pool and watches both
/// `actions/` and `scripts/` (plus ancestor anchors) for live reloads.
#[derive(Clone)]
pub struct Registry(Arc<RegistryInner>);

impl Registry {
    /// Start a live-reloading registry under `scope` for `search_dirs`.
    #[must_use]
    pub fn start(scope: &Scope, search_dirs: SearchDirs) -> Self {
        let task_owner = scope.named_child("Context actions registry");
        let (updates_tx, _) = watch::channel(CatalogUpdate::default());
        let inner = Arc::new(RegistryInner {
            catalog: RwLock::new(Arc::new(Catalog::default())),
            updates: updates_tx,
            _task_owner: task_owner,
        });

        let worker_scope = (*inner._task_owner).clone();
        if worker_scope.has_runtime() {
            let weak = Arc::downgrade(&inner);
            let run_scope = worker_scope.clone();
            drop(
                worker_scope.spawn_named("Watch context actions", async move {
                    run_registry_loop(weak, run_scope, search_dirs).await;
                }),
            );
        }

        Self(inner)
    }

    /// Construct a static in-memory registry (useful for isolated tests without filesystem watches).
    #[must_use]
    pub fn from_catalog(catalog: Catalog) -> Self {
        let diagnostics = catalog.diagnostics.clone();
        let (updates_tx, _) = watch::channel(CatalogUpdate {
            revision: 1,
            diagnostics,
        });
        Self(Arc::new(RegistryInner {
            catalog: RwLock::new(Arc::new(catalog)),
            updates: updates_tx,
            _task_owner: Scope::default().named_child("Static context actions"),
        }))
    }

    /// Current immutable action catalog snapshot (non-blocking O(1) read for UI context menus).
    #[must_use]
    pub fn snapshot(&self) -> Arc<Catalog> {
        self.0
            .catalog
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Subscribe to catalog reloads and newly reported configuration diagnostics.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<CatalogUpdate> {
        self.0.updates.subscribe()
    }
}

async fn run_registry_loop(
    weak: std::sync::Weak<RegistryInner>,
    scope: Scope,
    search_dirs: SearchDirs,
) {
    let (raw_tx, mut raw_rx) = mpsc::channel::<()>(8);
    let mut sources = Sources::new(raw_tx);
    let mut revision = 0u64;

    let initial_targets = search_dirs.watch_targets(&[]);
    if let Err(error) = sources.set_paths(initial_targets) {
        tracing::warn!(%error, "context actions watcher unavailable");
    }

    let cancel = scope.token();
    loop {
        let dirs_clone = search_dirs.clone();
        let load_task =
            scope.spawn_blocking_named("Load context actions", move || load_from_dirs(&dirs_clone));
        let Ok(catalog) = load_task.await else {
            break;
        };

        for diag in &catalog.diagnostics {
            tracing::warn!(
                path = %diag.path.display(),
                detail = %diag.message,
                "context action configuration diagnostic"
            );
        }

        let watch_targets = search_dirs.watch_targets(&catalog.script_watch_dirs);
        if let Err(error) = sources.set_paths(watch_targets) {
            tracing::warn!(%error, "cannot update context actions watches");
        }

        let Some(inner) = weak.upgrade() else {
            break;
        };
        revision = revision.saturating_add(1);
        let diagnostics = catalog.diagnostics.clone();
        *inner
            .catalog
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(catalog);
        inner.updates.send_replace(CatalogUpdate {
            revision,
            diagnostics,
        });
        drop(inner);

        let notified = tokio::select! {
            () = cancel.cancelled() => None,
            item = raw_rx.recv() => item,
        };
        if notified.is_none() {
            break;
        }
        tokio::select! {
            () = cancel.cancelled() => break,
            () = tokio::time::sleep(WATCH_DEBOUNCE) => {}
        }
        while raw_rx.try_recv().is_ok() {}
        if let Err(error) = sources.refresh() {
            tracing::warn!(%error, "cannot refresh context actions watches");
        }
    }
}
