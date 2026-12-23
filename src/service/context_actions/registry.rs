//! Process-wide live-reloading registry for drop-in `scripts/`.

use std::{
    future::Future,
    path::PathBuf,
    sync::{Arc, RwLock},
    time::Duration,
};

use tokio::sync::{mpsc, watch};

use crate::service::{
    desktop::watch::Sources,
    task_manager::{Owner as TaskOwner, Scope},
};

use super::loader::{ScriptCatalog, ScriptDiagnostic, ScriptDirs, load_scripts_from_dirs};

const WATCH_DEBOUNCE: Duration = Duration::from_millis(150);

/// Revision notification emitted whenever the scripts catalog reloads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptsUpdate {
    pub revision: u64,
    pub diagnostics: Vec<ScriptDiagnostic>,
}

struct RegistryInner {
    catalog: RwLock<Arc<ScriptCatalog>>,
    updates: watch::Sender<ScriptsUpdate>,
    _task_owner: TaskOwner,
}

/// Shared, cheaply cloneable handle to the active drop-in scripts catalog.
///
/// Scans `scripts/` directories asynchronously on `Scope`'s blocking pool and watches both
/// `scripts/` subdirectories and ancestor anchors for live reloads.
#[derive(Clone)]
pub struct ScriptsRegistry(Arc<RegistryInner>);

impl ScriptsRegistry {
    /// Start a live-reloading registry under `scope` for `script_dirs`.
    #[must_use]
    pub fn start(scope: &Scope, script_dirs: ScriptDirs) -> Self {
        let task_owner = scope.named_child("Scripts registry");
        let (updates_tx, _) = watch::channel(ScriptsUpdate::default());
        let inner = Arc::new(RegistryInner {
            catalog: RwLock::new(Arc::new(ScriptCatalog::default())),
            updates: updates_tx,
            _task_owner: task_owner,
        });

        let worker_scope = (*inner._task_owner).clone();
        if worker_scope.has_runtime() {
            let weak = Arc::downgrade(&inner);
            let run_scope = worker_scope.clone();
            drop(
                worker_scope.spawn_named("Watch drop-in scripts", async move {
                    run_registry_loop(weak, run_scope, script_dirs).await;
                }),
            );
        }

        Self(inner)
    }

    /// Construct a static in-memory registry (useful for isolated tests without filesystem watches).
    #[must_use]
    pub fn from_catalog(catalog: ScriptCatalog) -> Self {
        let diagnostics = catalog.diagnostics.clone();
        let (updates_tx, _) = watch::channel(ScriptsUpdate {
            revision: 1,
            diagnostics,
        });
        Self(Arc::new(RegistryInner {
            catalog: RwLock::new(Arc::new(catalog)),
            updates: updates_tx,
            _task_owner: Scope::default().named_child("Static scripts"),
        }))
    }

    /// Current immutable scripts catalog snapshot (non-blocking O(1) read for UI context menus).
    #[must_use]
    pub fn snapshot(&self) -> Arc<ScriptCatalog> {
        self.0
            .catalog
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Subscribe to catalog reloads and newly reported script diagnostics.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<ScriptsUpdate> {
        self.0.updates.subscribe()
    }
}

/// Shared filesystem-watch + debounce + reload loop used by live-reloading catalog registries.
pub(crate) async fn run_watched_catalog_loop<Catalog, LoadFut>(
    label: &'static str,
    scope: Scope,
    initial_targets: Vec<PathBuf>,
    mut load: impl FnMut(Scope) -> LoadFut,
    mut watch_targets: impl FnMut(&Catalog) -> Vec<PathBuf>,
    mut publish: impl FnMut(u64, Catalog) -> bool,
) where
    LoadFut: Future<Output = Option<Catalog>>,
{
    let (raw_tx, mut raw_rx) = mpsc::channel::<()>(8);
    let mut sources = Sources::new(raw_tx);
    let mut revision = 0u64;

    if let Err(error) = sources.set_directories(initial_targets) {
        tracing::warn!(%error, "{label} watcher unavailable");
    }

    let cancel = scope.token();
    loop {
        if cancel.is_cancelled() {
            break;
        }
        let Some(catalog) = load(scope.clone()).await else {
            break;
        };
        if cancel.is_cancelled() {
            break;
        }

        let targets = watch_targets(&catalog);
        if let Err(error) = sources.set_directories(targets) {
            tracing::warn!(%error, "cannot update {label} watches");
        }

        revision = revision.saturating_add(1);
        if !publish(revision, catalog) {
            break;
        }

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
            tracing::warn!(%error, "cannot refresh {label} watches");
        }
    }
}

async fn run_registry_loop(
    weak: std::sync::Weak<RegistryInner>,
    scope: Scope,
    script_dirs: ScriptDirs,
) {
    let initial_targets = script_dirs.watch_targets(&[]);
    let load_dirs = script_dirs.clone();
    run_watched_catalog_loop(
        "drop-in scripts",
        scope,
        initial_targets,
        move |scope| {
            let dirs = load_dirs.clone();
            async move {
                scope
                    .spawn_blocking_named("Load drop-in scripts", move || {
                        load_scripts_from_dirs(&dirs)
                    })
                    .await
                    .ok()
            }
        },
        move |catalog| {
            for diag in &catalog.diagnostics {
                tracing::warn!(
                    path = %diag.path.display(),
                    detail = %diag.message,
                    "drop-in script diagnostic"
                );
            }
            script_dirs.watch_targets(&catalog.watch_dirs)
        },
        move |revision, catalog| {
            let Some(inner) = weak.upgrade() else {
                return false;
            };
            let diagnostics = catalog.diagnostics.clone();
            *inner
                .catalog
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(catalog);
            inner.updates.send_replace(ScriptsUpdate {
                revision,
                diagnostics,
            });
            true
        },
    )
    .await;
}
