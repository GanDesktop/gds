//! Process-wide live-reloading registry and concurrent probe coordinator for JS plugins.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, RwLock},
    time::Duration,
};

use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::service::{
    desktop::{mime::MimeDatabase, watch::Sources},
    task_manager::{Owner as TaskOwner, Scope},
};

use super::{
    loader::{PluginSearchDirs, discover_plugins},
    model::{PluginContext, PluginDiagnostic, PluginRuntimeConfig, ResolvedPluginMenu},
    runtime::{LoadedPlugin, load_plugin},
};

const WATCH_DEBOUNCE: Duration = Duration::from_millis(150);

/// Immutable snapshot of all validated JS plugins and current diagnostics.
#[derive(Clone, Debug, Default)]
pub struct PluginCatalog {
    pub revision: u64,
    pub plugins: Vec<Arc<LoadedPlugin>>,
    pub diagnostics: Vec<PluginDiagnostic>,
    pub watch_dirs: Vec<PathBuf>,
    pub config: PluginRuntimeConfig,
}

impl PluginCatalog {
    /// True if no plugins are loaded at all (fast O(1) skip for right-clicks).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// Zero-JS-overhead static projection across all loaded plugins.
    #[must_use]
    pub fn collect_static_menu(
        &self,
        snap: &PluginContext,
        mime_db: &MimeDatabase,
    ) -> ResolvedPluginMenu {
        let mut merged = ResolvedPluginMenu::default();
        for plugin in &self.plugins {
            merged.merge(plugin.collect_static_menu(snap, mime_db));
        }
        merged
            .top_level
            .sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        merged
            .actions_submenu
            .sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        merged
    }

    /// True if at least one loaded plugin has a dynamic `when`, dynamic property, `resolve`, or
    /// `provider` applicable to `snap`.
    #[must_use]
    pub fn needs_js_probe(&self, snap: &PluginContext, mime_db: &MimeDatabase) -> bool {
        self.plugins
            .iter()
            .any(|plugin| plugin.needs_js_probe(snap, mime_db))
    }

    /// Concurrently probe every plugin needing JS evaluation for `snap` under `cancel`.
    pub async fn probe_dynamic_menu(
        &self,
        snap: &PluginContext,
        mime_db: Arc<MimeDatabase>,
        scope: &Scope,
        cancel: CancellationToken,
    ) -> ResolvedPluginMenu {
        if cancel.is_cancelled() || self.plugins.is_empty() {
            return ResolvedPluginMenu::default();
        }
        let matching: Vec<Arc<LoadedPlugin>> = self
            .plugins
            .iter()
            .filter(|plugin| plugin.needs_js_probe(snap, &mime_db))
            .cloned()
            .collect();
        if matching.is_empty() {
            return ResolvedPluginMenu::default();
        }

        let mut handles = Vec::with_capacity(matching.len());
        for plugin in matching {
            let snap_clone = snap.clone();
            let mime_clone = Arc::clone(&mime_db);
            let scope_clone = scope.clone();
            let cancel_clone = cancel.clone();
            handles.push(scope.spawn_named("Probe JS plugin menu", async move {
                plugin
                    .probe_dynamic_menu(&snap_clone, mime_clone, &scope_clone, cancel_clone)
                    .await
            }));
        }

        let mut merged = ResolvedPluginMenu::default();
        for handle in handles {
            if let Ok(menu) = handle.await {
                merged.merge(menu);
            }
        }
        merged
            .top_level
            .sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        merged
            .actions_submenu
            .sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        merged
    }
}

/// Discover, compile, and validate all plugins under `dirs`.
pub async fn load_plugins_from_dirs(
    dirs: &PluginSearchDirs,
    config: PluginRuntimeConfig,
    scope: &Scope,
) -> PluginCatalog {
    let dirs_clone = dirs.clone();
    let discovered = if scope.has_runtime() {
        match scope
            .spawn_blocking_named("Discover JS plugins", move || discover_plugins(&dirs_clone))
            .await
        {
            Ok(found) => found,
            Err(_) => {
                return PluginCatalog {
                    config,
                    ..PluginCatalog::default()
                };
            }
        }
    } else {
        discover_plugins(&dirs_clone)
    };

    let mut diagnostics = discovered.diagnostics;
    let mut plugins = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut try_exec_cache = HashMap::new();

    for entry in discovered.plugins {
        if scope.token().is_cancelled() {
            break;
        }
        match load_plugin(&entry, config, scope, &mut try_exec_cache).await {
            Ok(loaded) => {
                if !seen_ids.insert(loaded.id.clone()) {
                    diagnostics.push(PluginDiagnostic {
                        path: entry.entry_path,
                        message: format!(
                            "duplicate plugin id `{}`; keeping earlier definition",
                            loaded.id
                        ),
                    });
                    continue;
                }
                plugins.push(loaded);
            }
            Err(diag) => diagnostics.push(diag),
        }
    }

    PluginCatalog {
        revision: 0,
        plugins,
        diagnostics,
        watch_dirs: discovered.watch_dirs,
        config,
    }
}

/// Reload notification published whenever JS plugins are rescanned.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginCatalogUpdate {
    pub revision: u64,
    pub diagnostics: Vec<PluginDiagnostic>,
}

struct PluginRegistryInner {
    catalog: RwLock<Arc<PluginCatalog>>,
    config: PluginRuntimeConfig,
    updates: watch::Sender<PluginCatalogUpdate>,
    _task_owner: TaskOwner,
}

/// Shared handle to the live-reloading JS plugin catalog.
#[derive(Clone)]
pub struct PluginRegistry(Arc<PluginRegistryInner>);

impl PluginRegistry {
    /// Start a live-reloading JS plugin registry under `scope`.
    #[must_use]
    pub fn start(
        scope: &Scope,
        search_dirs: PluginSearchDirs,
        config: PluginRuntimeConfig,
    ) -> Self {
        let task_owner = scope.named_child("JS plugins registry");
        let (updates_tx, _) = watch::channel(PluginCatalogUpdate::default());
        let inner = Arc::new(PluginRegistryInner {
            catalog: RwLock::new(Arc::new(PluginCatalog {
                config,
                ..PluginCatalog::default()
            })),
            config,
            updates: updates_tx,
            _task_owner: task_owner,
        });

        let worker_scope = (*inner._task_owner).clone();
        if worker_scope.has_runtime() {
            let weak = Arc::downgrade(&inner);
            let run_scope = worker_scope.clone();
            drop(worker_scope.spawn_named("Watch JS plugins", async move {
                run_plugin_registry_loop(weak, run_scope, search_dirs, config).await;
            }));
        }

        Self(inner)
    }

    /// Construct a static in-memory registry (ideal for headless & isolated unit tests).
    #[must_use]
    pub fn from_catalog(catalog: PluginCatalog) -> Self {
        let mut catalog = catalog;
        catalog.revision = 1;
        let config = catalog.config;
        let diagnostics = catalog.diagnostics.clone();
        let (updates_tx, _) = watch::channel(PluginCatalogUpdate {
            revision: 1,
            diagnostics,
        });
        Self(Arc::new(PluginRegistryInner {
            catalog: RwLock::new(Arc::new(catalog)),
            config,
            updates: updates_tx,
            _task_owner: Scope::default().named_child("Static JS plugins"),
        }))
    }

    /// Current immutable plugin catalog snapshot (O(1) non-blocking read).
    #[must_use]
    pub fn snapshot(&self) -> Arc<PluginCatalog> {
        self.0
            .catalog
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Active timing and sandbox configuration.
    #[must_use]
    pub fn config(&self) -> PluginRuntimeConfig {
        self.0.config
    }

    /// Subscribe to catalog reload revisions and configuration diagnostics.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<PluginCatalogUpdate> {
        self.0.updates.subscribe()
    }
}

async fn run_plugin_registry_loop(
    weak: std::sync::Weak<PluginRegistryInner>,
    scope: Scope,
    search_dirs: PluginSearchDirs,
    config: PluginRuntimeConfig,
) {
    let (raw_tx, mut raw_rx) = mpsc::channel::<()>(8);
    let mut sources = Sources::new(raw_tx);
    let mut revision = 0u64;

    let initial_targets = search_dirs.watch_targets(&[]);
    if let Err(error) = sources.set_directories(initial_targets) {
        tracing::warn!(%error, "JS plugins watcher unavailable");
    }

    let cancel = scope.token();
    loop {
        if cancel.is_cancelled() {
            break;
        }
        let catalog = load_plugins_from_dirs(&search_dirs, config, &scope).await;
        if cancel.is_cancelled() {
            break;
        }

        for diag in &catalog.diagnostics {
            tracing::warn!(
                path = %diag.path.display(),
                detail = %diag.message,
                "JS plugin diagnostic"
            );
        }

        let watch_targets = search_dirs.watch_targets(&catalog.watch_dirs);
        if let Err(error) = sources.set_directories(watch_targets) {
            tracing::warn!(%error, "cannot update JS plugins watches");
        }

        let Some(inner) = weak.upgrade() else {
            break;
        };
        revision = revision.saturating_add(1);
        let mut catalog = catalog;
        catalog.revision = revision;
        let diagnostics = catalog.diagnostics.clone();
        *inner
            .catalog
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(catalog);
        inner.updates.send_replace(PluginCatalogUpdate {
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
            tracing::warn!(%error, "cannot refresh JS plugins watches");
        }
    }
}
