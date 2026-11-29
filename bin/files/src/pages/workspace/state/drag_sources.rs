//! Application-wide Files drag sources and each workspace's own registration.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use gds::app::Gds;
use zgui::prelude::*;
use zgui::reactive::{StoredValue, on_cleanup_local, prelude::IsDisposed};

use crate::shared::lib::ApplicationService;

#[derive(PartialEq)]
struct Batch {
    paths: HashSet<PathBuf>,
    all_directories: bool,
}

pub(in crate::pages::workspace) type DragWindow = StoredValue<(), LocalStorage>;
type Batches = RwSignal<HashMap<DragWindow, Batch>, LocalStorage>;

#[derive(Clone, Copy)]
pub(in crate::pages::workspace) struct DragRegistry {
    active: Batches,
}

impl DragRegistry {
    pub fn new() -> Self {
        Self {
            active: RwSignal::new_local(HashMap::new()),
        }
    }

    pub fn open_window(&self) -> DragSources {
        let sources = DragSources {
            window: DragWindow::new_local(()),
            active: self.active,
        };
        on_cleanup_local(move || sources.clear());
        sources
    }
}

#[derive(Clone, Copy)]
pub(in crate::pages::workspace) struct DragSources {
    pub window: DragWindow,
    active: Batches,
}

impl DragSources {
    pub fn for_application(app: &Gds) -> Self {
        let registry = app.with(|| {
            ApplicationService::<DragRegistry>::get().unwrap_or_else(|| {
                let registry = DragRegistry::new();
                ApplicationService::install(registry);
                registry
            })
        });
        registry.open_window()
    }

    pub fn is_open(self) -> bool {
        !self.window.is_disposed() && !self.active.is_disposed()
    }

    pub fn local_paths(self) -> Option<HashSet<PathBuf>> {
        self.active.try_with_untracked(|active| {
            active
                .get(&self.window)
                .map(|batch| batch.paths.clone())
                .unwrap_or_default()
        })
    }

    pub fn set(self, paths: impl IntoIterator<Item = PathBuf>, all_directories: bool) {
        if !self.is_open() {
            return;
        }
        let paths: HashSet<_> = paths.into_iter().collect();
        if paths.is_empty() {
            self.clear();
            return;
        }
        let batch = Batch {
            paths,
            all_directories,
        };
        self.active.maybe_update(|map| {
            if map.get(&self.window) == Some(&batch) {
                return false;
            }
            map.insert(self.window, batch);
            true
        });
    }

    pub fn clear(self) {
        self.active
            .maybe_update(|map| map.remove(&self.window).is_some());
    }

    pub fn is_empty_untracked(self) -> bool {
        self.active
            .with_untracked(|map| !map.contains_key(&self.window))
    }

    pub fn contains(self, path: &Path) -> bool {
        self.active
            .with(|map| map.values().any(|batch| batch.paths.contains(path)))
    }

    pub fn is_source(self, path: &Path) -> bool {
        self.active
            .with_untracked(|map| map.values().any(|batch| batch.paths.contains(path)))
    }

    pub fn has_active_sources(self) -> bool {
        self.active.with_untracked(|map| !map.is_empty())
    }

    pub fn all_sources_are_directories(self) -> bool {
        self.active.with_untracked(|map| {
            !map.is_empty() && map.values().all(|batch| batch.all_directories)
        })
    }

    pub fn is_strict_descendant_of_source(self, destination: &Path) -> bool {
        self.active.with_untracked(|map| {
            map.values().any(|batch| {
                batch
                    .paths
                    .iter()
                    .any(|src| destination != src && destination.starts_with(src))
            })
        })
    }

    pub fn all_sources_have_parent(self, destination: &Path) -> bool {
        self.active.with_untracked(|map| {
            !map.is_empty()
                && map.values().all(|batch| {
                    batch
                        .paths
                        .iter()
                        .all(|src| src.parent() == Some(destination))
                })
        })
    }

    pub fn active_sources_all_directories_for(self, paths: &[PathBuf]) -> Option<bool> {
        self.active.with_untracked(|map| {
            map.values().find_map(|batch| {
                (batch.paths.len() == paths.len() && paths.iter().all(|p| batch.paths.contains(p)))
                    .then_some(batch.all_directories)
            })
        })
    }
}
