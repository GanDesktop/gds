//! Process-wide FreeDesktop Icon Theme cache, raster/symbolic renderer, and [`ThemedIcon`] component.
//!
//! Resolves system icon theme artwork asynchronously on Tokio with an in-memory LRU cache
//! (never writing system icons into `~/.cache/thumbnails/`), rendering full-color PNG/SVG icons
//! via [`ImageBytes`] and `*-symbolic` SVGs via `<vector>` with `currentColor` inheritance, while
//! always guaranteeing an instant bundled Lucide [`IconName`] fallback.

mod decode;
mod lucide;
#[cfg(test)]
mod tests;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Weak},
    time::Duration,
};

use tokio::sync::mpsc;
use zgui::prelude::*;
use zgui::reactive::{
    ArcTrigger, LocalStorage, Memo, Owner, RenderEffect, RwSignal, Signal, StoredValue, Task,
    spawn_local,
};
use zgui::view::Either;
use zgui::vocab::{PropValue, SharedString};
use zgui::{component, css, view};
use zgui_image::ImageBytes;

use crate::app::{Gds, Tasks};
use crate::appearance::icon_theme::{
    IconFormat, IconStyle, IconThemeIndex, ResolvedIcon, Source as IconThemeSource,
    detect_system_icon_theme_with_portal, system_theme_watch_paths, xdg_icon_search_roots,
    xdg_pixmap_search_roots,
};
use crate::service::desktop::watch::Sources;
use crate::service::task_manager::{self, Owner as TaskOwner};
use crate::ui::icon::{IconName, IconProps};

pub use lucide::resolve_lucide_icon;

const THEMED_ICON_SHEET: &str = "gds-themed-icon";
const THEMED_ICON_CSS: &str = css!(
    r#"
    .gds-themed-icon {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        flex-shrink: 0;
        overflow: hidden;
    }

    .gds-themed-icon__img {
        width: 100%;
        height: 100%;
        object-fit: contain;
    }
    "#
);

const MAX_CACHED_ASSETS: usize = 512;
const LRU_COMPACT_MIN_LEN: usize = 64;
const LRU_COMPACT_FACTOR: usize = 4;
const WATCH_DEBOUNCE: Duration = Duration::from_millis(150);

/// Ordered list of FreeDesktop Icon Naming Spec candidate names (most specific first).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct IconCandidates(pub Vec<SharedString>);

impl IconCandidates {
    #[must_use]
    pub fn empty() -> Self {
        Self(Vec::new())
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn push(&mut self, name: impl Into<SharedString>) {
        let value = name.into();
        if !value.is_empty() && !self.0.iter().any(|existing| existing == &value) {
            self.0.push(value);
        }
    }
}

impl From<&'static str> for IconCandidates {
    fn from(value: &'static str) -> Self {
        let mut list = Self::empty();
        list.push(value);
        list
    }
}

impl From<String> for IconCandidates {
    fn from(value: String) -> Self {
        let mut list = Self::empty();
        list.push(value);
        list
    }
}

impl From<SharedString> for IconCandidates {
    fn from(value: SharedString) -> Self {
        let mut list = Self::empty();
        list.push(value);
        list
    }
}

impl From<Vec<&'static str>> for IconCandidates {
    fn from(values: Vec<&'static str>) -> Self {
        let mut list = Self::empty();
        for value in values {
            list.push(value);
        }
        list
    }
}

impl From<Vec<String>> for IconCandidates {
    fn from(values: Vec<String>) -> Self {
        let mut list = Self::empty();
        for value in values {
            list.push(value);
        }
        list
    }
}

impl From<Vec<SharedString>> for IconCandidates {
    fn from(values: Vec<SharedString>) -> Self {
        let mut list = Self::empty();
        for value in values {
            list.push(value);
        }
        list
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AssetKey {
    Raster { path: PathBuf, raster_px: u32 },
    SymbolicSvg(PathBuf),
    LocalFile { path: PathBuf, raster_px: u32 },
}

#[derive(Clone)]
enum DecodedAsset {
    Loading,
    Raster(ImageBytes),
    SymbolicSvg(SharedString),
    Failed,
}

impl PartialEq for DecodedAsset {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Loading, Self::Loading) | (Self::Failed, Self::Failed) => true,
            (Self::Raster(left), Self::Raster(right)) => left.url() == right.url(),
            (Self::SymbolicSvg(left), Self::SymbolicSvg(right)) => left == right,
            _ => false,
        }
    }
}

struct CachedAsset {
    request_id: u64,
    lru_seq: u64,
    state: DecodedAsset,
    trigger: Arc<ArcTrigger>,
}

fn touch_lru_entry(
    assets: &mut HashMap<AssetKey, CachedAsset>,
    lru: &mut VecDeque<(u64, AssetKey)>,
    clock: &Cell<u64>,
    key: &AssetKey,
) {
    let Some(entry) = assets.get_mut(key) else {
        return;
    };
    let seq = clock.get().wrapping_add(1);
    clock.set(seq);
    entry.lru_seq = seq;
    lru.push_back((seq, key.clone()));
    let limit = assets.len().max(LRU_COMPACT_MIN_LEN) * LRU_COMPACT_FACTOR;
    if lru.len() > limit {
        lru.retain(|(recorded, k)| assets.get(k).is_some_and(|e| e.lru_seq == *recorded));
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
struct WatcherState {
    sources: Sources,
    _task_owner: TaskOwner,
    _ui_task: Task,
}

struct RegistryInner {
    desktop: crate::appearance::DesktopAppearance,
    owner: Owner,
    tasks: Tasks,
    source: RwSignal<IconThemeSource, LocalStorage>,
    enabled: RwSignal<bool, LocalStorage>,
    revision: RwSignal<u64, LocalStorage>,
    index: RefCell<Option<Arc<IconThemeIndex>>>,
    pinned_theme: RefCell<Option<String>>,
    theme_generation: Cell<u64>,
    next_request_id: Cell<u64>,
    lru_clock: Cell<u64>,
    decode_owner: RefCell<TaskOwner>,
    decode_tasks: RefCell<HashMap<AssetKey, Task>>,
    refresh_owner: RefCell<TaskOwner>,
    refresh_task: RefCell<Option<Task>>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    watcher: RefCell<Option<WatcherState>>,
    loading_index: Cell<bool>,
    refresh_queued: Cell<bool>,
    assets: RefCell<HashMap<AssetKey, CachedAsset>>,
    triggers: RefCell<HashMap<AssetKey, Weak<ArcTrigger>>>,
    lru: RefCell<VecDeque<(u64, AssetKey)>>,
    #[cfg(test)]
    test_roots: RefCell<Option<(Vec<PathBuf>, Vec<PathBuf>)>>,
    #[cfg(test)]
    test_watch_paths: RefCell<Option<Vec<PathBuf>>>,
    #[cfg(test)]
    max_cached_assets: Cell<usize>,
}

/// Shared UI-thread icon theme lookup and decoded-asset cache registry.
#[derive(Clone)]
pub struct IconThemeRegistry(Rc<RegistryInner>);

impl IconThemeRegistry {
    pub(crate) fn new(
        owner: Owner,
        tasks: Tasks,
        desktop: crate::appearance::DesktopAppearance,
    ) -> Self {
        let decode_owner = tasks.scope().named_child("Themed icon decode");
        let refresh_owner = tasks.scope().named_child("Themed icon index");
        owner.with(|| {
            Self(Rc::new(RegistryInner {
                desktop,
                owner: owner.clone(),
                tasks,
                source: RwSignal::new_local(IconThemeSource::default()),
                enabled: RwSignal::new_local(true),
                revision: RwSignal::new_local(0),
                index: RefCell::new(None),
                pinned_theme: RefCell::new(None),
                theme_generation: Cell::new(0),
                next_request_id: Cell::new(0),
                lru_clock: Cell::new(0),
                decode_owner: RefCell::new(decode_owner),
                decode_tasks: RefCell::new(HashMap::new()),
                refresh_owner: RefCell::new(refresh_owner),
                refresh_task: RefCell::new(None),
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                watcher: RefCell::new(None),
                loading_index: Cell::new(false),
                refresh_queued: Cell::new(false),
                assets: RefCell::new(HashMap::new()),
                triggers: RefCell::new(HashMap::new()),
                lru: RefCell::new(VecDeque::new()),
                #[cfg(test)]
                test_roots: RefCell::new(None),
                #[cfg(test)]
                test_watch_paths: RefCell::new(None),
                #[cfg(test)]
                max_cached_assets: Cell::new(MAX_CACHED_ASSETS),
            }))
        })
    }

    /// Returns the active icon theme source (reactive).
    pub fn source(&self) -> IconThemeSource {
        self.0.source.get()
    }

    /// Enables or disables external icon theme resolution (when disabled, renders built-in GDS Lucide).
    pub fn set_enabled(&self, enabled: bool) {
        if self.0.enabled.get_untracked() != enabled {
            self.0.enabled.set(enabled);
        }
    }

    /// Returns whether external icon theme resolution is currently enabled (reactive).
    pub fn enabled(&self) -> bool {
        self.0.enabled.get()
    }

    /// Applies an [`IconThemeSource`] selection (`System`, built-in `Lucide`, or `Custom(id)`),
    /// loading or switching the active theme index asynchronously when an external theme is used.
    pub fn apply_source(&self, source: IconThemeSource) {
        let normalized = match source {
            IconThemeSource::Custom(name) => {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    IconThemeSource::System
                } else {
                    IconThemeSource::Custom(trimmed.to_owned())
                }
            }
            other => other,
        };
        if self.0.source.with_untracked(|cur| *cur != normalized) {
            self.0.source.set(normalized.clone());
        }
        match normalized {
            IconThemeSource::Lucide => {
                *self.0.pinned_theme.borrow_mut() = None;
                self.cancel_refresh();
                self.stop_watcher();
                *self.0.index.borrow_mut() = None;
                self.clear_assets();
                self.bump_revision();
            }
            IconThemeSource::System => {
                *self.0.pinned_theme.borrow_mut() = None;
                self.sync_watcher();
                self.refresh();
            }
            IconThemeSource::Custom(name) => {
                *self.0.pinned_theme.borrow_mut() = Some(name);
                self.sync_watcher();
                self.refresh();
            }
        }
    }

    /// Overrides the active icon theme (`None` follows the active desktop theme).
    pub fn set_theme_override(&self, theme: Option<String>) {
        match theme
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty())
        {
            Some(name) => self.apply_source(IconThemeSource::Custom(name)),
            None => self.apply_source(IconThemeSource::System),
        }
    }

    /// Installs an already-built [`IconThemeIndex`] immediately (useful for isolated tests).
    pub fn install_index(&self, index: Arc<IconThemeIndex>) {
        if matches!(self.0.source.get_untracked(), IconThemeSource::Lucide) {
            self.0.source.set(IconThemeSource::System);
        }
        self.cancel_refresh();
        *self.0.index.borrow_mut() = Some(index);
        self.clear_assets();
        self.sync_watcher();
        self.bump_revision();
    }

    /// Re-detects the active theme and asynchronously rebuilds the index whenever the theme name
    /// or its on-disk directories/`index.theme` stamps changed.
    pub fn refresh(&self) {
        if matches!(self.0.source.get_untracked(), IconThemeSource::Lucide) {
            return;
        }
        self.sync_watcher();
        if self.0.loading_index.replace(true) {
            self.0.refresh_queued.set(true);
            return;
        }
        let pinned = self.0.pinned_theme.borrow().clone();
        let desktop = self.0.desktop.snapshot();
        let current_index = self.0.index.borrow().clone();
        let start_gen = self.0.theme_generation.get();
        let (icon_roots, pixmap_roots) = self.search_roots();
        let weak = Rc::downgrade(&self.0);
        let scope = (*self.0.refresh_owner.borrow()).clone();
        let owner = self.0.owner.clone();
        let task = scope.spawn_blocking_named("Load desktop icon theme index", move || {
            let target = pinned
                .unwrap_or_else(|| detect_system_icon_theme_with_portal(desktop.icon_theme()));
            if current_index
                .as_ref()
                .is_some_and(|idx| idx.is_current_for(&target, &icon_roots, &pixmap_roots))
            {
                return None;
            }
            Some(Arc::new(IconThemeIndex::load_from_roots(
                &target,
                &icon_roots,
                &pixmap_roots,
            )))
        });
        let ui_task = owner.with(|| {
            spawn_local(async move {
                let outcome = task.await;
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let registry = Self(inner);
                registry.0.loading_index.set(false);
                let _ = registry.0.refresh_task.borrow_mut().take();
                if registry.0.theme_generation.get() != start_gen
                    || matches!(registry.0.source.get_untracked(), IconThemeSource::Lucide)
                {
                    if registry.0.refresh_queued.replace(false)
                        && !matches!(registry.0.source.get_untracked(), IconThemeSource::Lucide)
                    {
                        registry.refresh();
                    }
                    return;
                }
                match outcome {
                    Ok(Some(next_index)) => {
                        *registry.0.index.borrow_mut() = Some(next_index);
                        registry.clear_assets();
                        registry.sync_watcher();
                        registry.bump_revision();
                    }
                    Ok(None) | Err(task_manager::Error::Closed(_)) => {}
                    Err(error) => {
                        tracing::warn!(%error, "failed to refresh desktop icon theme index");
                    }
                }
                if registry.0.refresh_queued.replace(false) {
                    registry.refresh();
                }
            })
        });
        let previous = self.0.refresh_task.borrow_mut().replace(ui_task);
        if let Some(previous) = previous {
            previous.cancel();
        }
    }

    /// Starts following the active desktop icon theme (detects initial theme, loads the
    /// index in the background, and watches desktop configuration files for live updates).
    pub fn follow_system(&self) {
        self.apply_source(IconThemeSource::System);
    }

    fn search_roots(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        #[cfg(test)]
        if let Some((icon_roots, pixmap_roots)) = self.0.test_roots.borrow().clone() {
            return (icon_roots, pixmap_roots);
        }
        (xdg_icon_search_roots(), xdg_pixmap_search_roots())
    }

    fn max_cached_assets(&self) -> usize {
        #[cfg(test)]
        {
            self.0.max_cached_assets.get()
        }
        #[cfg(not(test))]
        {
            MAX_CACHED_ASSETS
        }
    }

    fn cancel_refresh(&self) {
        self.0.loading_index.set(false);
        self.0.refresh_queued.set(false);
        let next_owner = self.0.tasks.scope().named_child("Themed icon index");
        let previous_owner = self.0.refresh_owner.replace(next_owner);
        let previous_task = self.0.refresh_task.borrow_mut().take();
        if let Some(task) = previous_task {
            task.cancel();
        }
        drop(previous_owner);
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn stop_watcher(&self) {
        let previous = self.0.watcher.borrow_mut().take();
        drop(previous);
    }

    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    fn stop_watcher(&self) {}

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn config_watch_paths(&self) -> Vec<PathBuf> {
        #[cfg(test)]
        if let Some(paths) = self.0.test_watch_paths.borrow().clone() {
            return paths;
        }
        system_theme_watch_paths()
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn collect_watch_paths(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let mut seen = HashSet::new();
        let mut push = |path: PathBuf| {
            if seen.insert(path.clone()) {
                paths.push(path);
            }
        };

        if matches!(self.0.source.get_untracked(), IconThemeSource::System) {
            for path in self.config_watch_paths() {
                push(path);
            }
        }

        if let Some(index) = self.0.index.borrow().as_ref() {
            for path in index.watch_paths() {
                push(path);
            }
        } else {
            let (icon_roots, pixmap_roots) = self.search_roots();
            let pinned = self.0.pinned_theme.borrow().clone();
            for root in icon_roots {
                if let Some(theme) = pinned.as_deref() {
                    let theme_dir = root.join(theme);
                    push(theme_dir.join("index.theme"));
                    push(theme_dir);
                }
                push(root);
            }
            for root in pixmap_roots {
                push(root);
            }
        }

        paths
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn sync_watcher(&self) {
        if matches!(self.0.source.get_untracked(), IconThemeSource::Lucide) {
            self.stop_watcher();
            return;
        }
        let watch_paths = self.collect_watch_paths();
        if watch_paths.is_empty() {
            return;
        }
        {
            let mut slot = self.0.watcher.borrow_mut();
            if let Some(state) = slot.as_mut() {
                if let Err(error) = state.sources.set_paths(watch_paths) {
                    tracing::warn!(%error, "cannot update icon theme watches");
                }
                return;
            }
        }
        if !self.0.tasks.scope().has_runtime() {
            return;
        }
        let (raw_tx, mut raw_rx) = mpsc::channel::<()>(4);
        let (ui_tx, mut ui_rx) = mpsc::channel::<()>(4);
        let mut sources = Sources::new(raw_tx);
        if let Err(error) = sources.set_paths(watch_paths) {
            tracing::warn!(%error, "icon theme watcher unavailable; will retry on refresh");
            return;
        }

        let task_owner = self.0.tasks.scope().named_child("Watch icon theme");
        let cancel = task_owner.token();
        drop(task_owner.spawn_named("Watch icon theme", async move {
            loop {
                let notified = tokio::select! {
                    _ = cancel.cancelled() => None,
                    value = raw_rx.recv() => value,
                };
                let Some(()) = notified else {
                    break;
                };
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(WATCH_DEBOUNCE) => {}
                }
                while raw_rx.try_recv().is_ok() {}
                match ui_tx.try_send(()) {
                    Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => {}
                    Err(mpsc::error::TrySendError::Closed(_)) => break,
                }
            }
        }));

        let weak = Rc::downgrade(&self.0);
        let ui_task = self.0.owner.with(|| {
            spawn_local(async move {
                while ui_rx.recv().await.is_some() {
                    let Some(inner) = weak.upgrade() else {
                        return;
                    };
                    let registry = Self(inner);
                    registry.refresh_watcher_sources();
                    registry.refresh();
                }
            })
        });

        *self.0.watcher.borrow_mut() = Some(WatcherState {
            sources,
            _task_owner: task_owner,
            _ui_task: ui_task,
        });
    }

    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    fn sync_watcher(&self) {}

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn refresh_watcher_sources(&self) {
        if let Some(state) = self.0.watcher.borrow_mut().as_mut()
            && let Err(error) = state.sources.refresh()
        {
            tracing::warn!(%error, "cannot refresh icon theme watches");
        }
    }

    fn clear_assets(&self) {
        self.0
            .theme_generation
            .set(self.0.theme_generation.get().wrapping_add(1));
        let next_owner = self.0.tasks.scope().named_child("Themed icon decode");
        let previous_owner = self.0.decode_owner.replace(next_owner);
        let cancelled_tasks: Vec<Task> = self
            .0
            .decode_tasks
            .borrow_mut()
            .drain()
            .map(|(_, task)| task)
            .collect();
        let dropped_assets: Vec<(AssetKey, CachedAsset)> =
            self.0.assets.borrow_mut().drain().collect();
        self.0.lru.borrow_mut().clear();
        let triggers: Vec<Arc<ArcTrigger>> = self
            .0
            .triggers
            .borrow_mut()
            .drain()
            .filter_map(|(_, weak)| weak.upgrade())
            .collect();
        for task in cancelled_tasks {
            task.cancel();
        }
        drop(dropped_assets);
        drop(previous_owner);
        for trigger in triggers {
            trigger.notify();
        }
    }

    fn bump_revision(&self) {
        self.0.revision.update(|rev| *rev = rev.wrapping_add(1));
    }

    fn asset_key(resolved: &ResolvedIcon, logical_size: f32) -> AssetKey {
        if resolved.is_symbolic && resolved.format == IconFormat::Svg {
            AssetKey::SymbolicSvg(resolved.path.clone())
        } else {
            AssetKey::Raster {
                path: resolved.path.clone(),
                raster_px: decode::bucket_raster_px(logical_size),
            }
        }
    }

    fn trigger_for_key(&self, key: &AssetKey) -> Arc<ArcTrigger> {
        let capacity = self.max_cached_assets().max(1);
        let mut triggers = self.0.triggers.borrow_mut();
        if let Some(existing) = triggers.get(key).and_then(Weak::upgrade) {
            return existing;
        }
        let trigger = Arc::new(ArcTrigger::new());
        triggers.insert(key.clone(), Arc::downgrade(&trigger));
        let limit = capacity.max(LRU_COMPACT_MIN_LEN) * LRU_COMPACT_FACTOR;
        if triggers.len() > limit {
            triggers.retain(|_, weak| weak.strong_count() > 0);
        }
        trigger
    }

    /// Pure reactive theme-index lookup (subscribes only to theme enable/source/revision).
    fn resolve_icon(
        &self,
        candidates: &IconCandidates,
        logical_size: f32,
        style: IconStyle,
    ) -> Option<(u64, ResolvedIcon)> {
        if !self.0.enabled.get()
            || matches!(self.0.source.get(), IconThemeSource::Lucide)
            || candidates.is_empty()
        {
            return None;
        }
        let _rev = self.0.revision.get();
        let theme_gen = self.0.theme_generation.get();
        let index = self.0.index.borrow().clone()?;
        let wanted_size = logical_size.round().clamp(16.0, 256.0) as u32;
        let resolved = index.resolve_first(&candidates.0, wanted_size, 1, style)?;
        Some((theme_gen, resolved))
    }

    /// Pure reactive cache read tracking only this asset's per-key [`ArcTrigger`].
    fn read_asset(
        &self,
        resolved: &ResolvedIcon,
        logical_size: f32,
    ) -> (Option<DecodedAsset>, Arc<ArcTrigger>) {
        let key = Self::asset_key(resolved, logical_size);
        let trigger = self.trigger_for_key(&key);
        let state = {
            let mut assets = self.0.assets.borrow_mut();
            let mut lru = self.0.lru.borrow_mut();
            let state = assets.get(&key).map(|entry| entry.state.clone());
            if state.is_some() {
                touch_lru_entry(&mut assets, &mut lru, &self.0.lru_clock, &key);
            }
            state
        };
        trigger.track();
        (state, trigger)
    }

    /// Reactively resolves `candidates`, schedules decoding on miss, and tracks only that asset key.
    #[cfg(test)]
    fn lookup_asset(
        &self,
        candidates: &IconCandidates,
        logical_size: f32,
        style: IconStyle,
    ) -> Option<DecodedAsset> {
        let (_, resolved) = self.resolve_icon(candidates, logical_size, style)?;
        let (state, trigger) = self.ensure_asset(&resolved, logical_size);
        trigger.track();
        Some(state)
    }

    /// Ensures `resolved` is cached or actively decoding on Tokio (non-tracking).
    fn ensure_asset(
        &self,
        resolved: &ResolvedIcon,
        logical_size: f32,
    ) -> (DecodedAsset, Arc<ArcTrigger>) {
        let key = Self::asset_key(resolved, logical_size);
        let path = resolved.path.clone();
        let format = resolved.format;
        let is_symbolic = resolved.is_symbolic;
        let raster_px = decode::bucket_raster_px(logical_size);
        self.ensure_decoded(key, "Decode themed icon", move || {
            if is_symbolic && format == IconFormat::Svg {
                decode::decode_symbolic_svg(&path)
                    .map_or(DecodedAsset::Failed, DecodedAsset::SymbolicSvg)
            } else {
                decode::decode_raster_icon(&path, format, raster_px)
                    .map_or(DecodedAsset::Failed, DecodedAsset::Raster)
            }
        })
    }

    fn local_asset_key(path: &std::path::Path, logical_size: f32) -> AssetKey {
        AssetKey::LocalFile {
            path: path.to_path_buf(),
            raster_px: decode::bucket_raster_px(logical_size),
        }
    }

    /// Pure reactive cache read for an explicit local icon file path, independent of whether
    /// external Icon Theme lookup is enabled.
    fn read_local_asset(
        &self,
        path: &std::path::Path,
        logical_size: f32,
    ) -> (Option<DecodedAsset>, Arc<ArcTrigger>) {
        let key = Self::local_asset_key(path, logical_size);
        let trigger = self.trigger_for_key(&key);
        let state = {
            let mut assets = self.0.assets.borrow_mut();
            let mut lru = self.0.lru.borrow_mut();
            let state = assets.get(&key).map(|entry| entry.state.clone());
            if state.is_some() {
                touch_lru_entry(&mut assets, &mut lru, &self.0.lru_clock, &key);
            }
            state
        };
        trigger.track();
        (state, trigger)
    }

    /// Ensures a local icon file is cached or actively decoding on Tokio (non-tracking).
    fn ensure_local_asset(
        &self,
        path: &std::path::Path,
        logical_size: f32,
    ) -> (DecodedAsset, Arc<ArcTrigger>) {
        let key = Self::local_asset_key(path, logical_size);
        let decode_path = path.to_path_buf();
        let raster_px = decode::bucket_raster_px(logical_size);
        self.ensure_decoded(
            key,
            "Decode local icon",
            move || match decode::decode_local_icon(&decode_path, raster_px) {
                Some(decode::LocalDecoded::Raster(bytes)) => DecodedAsset::Raster(bytes),
                Some(decode::LocalDecoded::SymbolicSvg(svg)) => DecodedAsset::SymbolicSvg(svg),
                None => DecodedAsset::Failed,
            },
        )
    }

    fn ensure_decoded(
        &self,
        key: AssetKey,
        task_name: &'static str,
        decode_fn: impl FnOnce() -> DecodedAsset + Send + 'static,
    ) -> (DecodedAsset, Arc<ArcTrigger>) {
        {
            let mut assets = self.0.assets.borrow_mut();
            let mut lru = self.0.lru.borrow_mut();
            if let Some(hit) = assets
                .get(&key)
                .map(|entry| (entry.state.clone(), Arc::clone(&entry.trigger)))
            {
                touch_lru_entry(&mut assets, &mut lru, &self.0.lru_clock, &key);
                return hit;
            }
        }

        let trigger = self.trigger_for_key(&key);
        let theme_gen = self.0.theme_generation.get();
        let request_id = self.0.next_request_id.get().wrapping_add(1);
        self.0.next_request_id.set(request_id);
        let capacity = self.max_cached_assets().max(1);
        let (evicted_assets, evicted_tasks) = {
            let mut assets = self.0.assets.borrow_mut();
            let mut lru = self.0.lru.borrow_mut();
            let mut decode_tasks = self.0.decode_tasks.borrow_mut();
            let mut removed_assets = Vec::new();
            let mut cancelled = Vec::new();
            while assets.len() >= capacity {
                let Some((seq, evicted)) = lru.pop_front() else {
                    break;
                };
                let is_current = assets
                    .get(&evicted)
                    .is_some_and(|entry| entry.lru_seq == seq);
                if !is_current {
                    continue;
                }
                if let Some(asset) = assets.remove(&evicted) {
                    removed_assets.push(asset);
                }
                if let Some(task) = decode_tasks.remove(&evicted) {
                    cancelled.push(task);
                }
            }
            let seq = self.0.lru_clock.get().wrapping_add(1);
            self.0.lru_clock.set(seq);
            assets.insert(
                key.clone(),
                CachedAsset {
                    request_id,
                    lru_seq: seq,
                    state: DecodedAsset::Loading,
                    trigger: Arc::clone(&trigger),
                },
            );
            lru.push_back((seq, key.clone()));
            (removed_assets, cancelled)
        };
        for task in evicted_tasks {
            task.cancel();
        }
        drop(evicted_assets);

        let weak = Rc::downgrade(&self.0);
        let scope = (*self.0.decode_owner.borrow()).clone();
        let owner = self.0.owner.clone();

        let job = scope.spawn_blocking_named(task_name, decode_fn);

        let task_key = key.clone();
        let ui_task = owner.with(|| {
            spawn_local(async move {
                let decoded = match job.await {
                    Ok(asset) => asset,
                    Err(task_manager::Error::Closed(_)) => return,
                    Err(_) => DecodedAsset::Failed,
                };
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let notify_trigger = {
                    if inner.theme_generation.get() != theme_gen {
                        return;
                    }
                    let mut assets = inner.assets.borrow_mut();
                    let _ = inner.decode_tasks.borrow_mut().remove(&key);
                    if let Some(entry) = assets.get_mut(&key)
                        && entry.request_id == request_id
                    {
                        entry.state = decoded;
                        Some(Arc::clone(&entry.trigger))
                    } else {
                        None
                    }
                };
                if let Some(trigger) = notify_trigger {
                    trigger.notify();
                }
            })
        });
        let previous = {
            let assets = self.0.assets.borrow();
            if assets
                .get(&task_key)
                .is_some_and(|entry| entry.request_id == request_id)
            {
                self.0.decode_tasks.borrow_mut().insert(task_key, ui_task)
            } else {
                Some(ui_task)
            }
        };
        drop(previous);

        (DecodedAsset::Loading, trigger)
    }
}

/// Renders a system Icon Theme icon with an instant bundled Lucide [`IconName`] fallback.
#[component]
pub fn ThemedIcon(
    /// Ordered FreeDesktop icon candidates (most specific first).
    #[prop(into)]
    candidates: Signal<IconCandidates, LocalStorage>,
    /// Bundled Lucide icon shown while loading or when no themed icon matches.
    #[prop(into)]
    fallback: Signal<IconName, LocalStorage>,
    /// Square icon side length in logical CSS pixels.
    #[prop(default = crate::appearance::tokens::ICON_SIZE)]
    size: f32,
    /// Prefer color artwork or monochrome `*-symbolic` icons.
    #[prop(default = IconStyle::Color)]
    icon_style: IconStyle,
    /// Optional accessible name; hidden from assistive technologies when omitted.
    #[prop(into, optional)]
    label: Option<String>,
    /// Extra CSS classes appended after `.gds-themed-icon`.
    #[prop(into, optional)]
    class: Classes,
    /// Forwarded element attributes, event listeners, and accessibility bindings.
    #[prop(attrs)]
    attrs: Attrs,
) -> impl IntoView {
    if zgui::view::current_host().is_some() {
        crate::ui::styles::install_ui_stylesheets();
        zgui::view::install_stylesheet(THEMED_ICON_SHEET, THEMED_ICON_CSS);
    }

    let size_px = format!("{size:.1}px");
    let semantics = Attrs::new().a11y_from(match label.clone() {
        Some(text) => A11yBinding::new(Role::Image).label(text),
        None => A11yBinding::new(Role::Image).hidden(true),
    });

    let target = Memo::new(move |_| {
        let names = candidates.get();
        Gds::try_current()
            .and_then(|gds| gds.ui().icon_theme().resolve_icon(&names, size, icon_style))
    });
    let fetch_effect = RenderEffect::new(move |_| {
        if let Some((_, icon)) = target.get()
            && let Some(gds) = Gds::try_current()
        {
            let _ = gds.ui().icon_theme().ensure_asset(&icon, size);
        }
    });
    let _fetch_effect = StoredValue::new_local(fetch_effect);
    let active_trigger: StoredValue<Option<Arc<ArcTrigger>>> = StoredValue::new(None);
    let asset = Memo::new(move |_| {
        let Some((_, icon)) = target.get() else {
            let _ = active_trigger.try_update_value(|slot| *slot = None);
            return None;
        };
        let Some(gds) = Gds::try_current() else {
            let _ = active_trigger.try_update_value(|slot| *slot = None);
            return None;
        };
        let (state, trigger) = gds.ui().icon_theme().read_asset(&icon, size);
        let _ = active_trigger.try_update_value(|slot| *slot = Some(trigger));
        state
    });
    let fallback_name = Signal::derive_local(move || {
        candidates
            .with(|names| resolve_lucide_icon(&names.0))
            .unwrap_or_else(|| fallback.get())
    });

    view! {
        box(
            class = "gds-themed-icon",
            class = class,
            style:width = size_px.clone(),
            style:height = size_px.clone(),
            {..semantics},
            {..attrs},
        ) {
            {move || match asset.get() {
                Some(DecodedAsset::Raster(bytes)) => Either::Left(
                    view! {
                        image(
                            class = "gds-themed-icon__img",
                            src = {Some(bytes.url())},
                            a11y:hidden = true,
                        )
                    }
                    .into_view(),
                ),
                Some(DecodedAsset::SymbolicSvg(svg)) => Either::Right(Either::Left(
                    view! {
                        vector(
                            class = "gds-icon",
                            var:--gds-icon-size = size_px.clone(),
                            prop:svg = PropValue::from(svg),
                            a11y:hidden = true,
                        )
                    }
                    .into_view(),
                )),
                Some(DecodedAsset::Loading | DecodedAsset::Failed) | None => {
                    Either::Right(Either::Right(
                        view! {
                            Icon(name = fallback_name, size = size)
                        }
                        .into_view(),
                    ))
                }
            }}
        }
    }
}

/// Renders an explicit local image or SVG icon file (bounded asynchronous decode via
/// [`IconThemeRegistry`]) with an optional bundled Lucide fallback.
#[component]
pub fn PathIcon(
    /// Absolute path to a local PNG/SVG/raster icon file.
    path: PathBuf,
    /// Optional Lucide icon shown while decoding or if the file cannot be decoded.
    #[prop(optional)]
    fallback: Option<IconName>,
    /// Square icon side length in logical CSS pixels.
    #[prop(default = crate::appearance::tokens::ICON_SIZE)]
    size: f32,
    /// Extra CSS classes appended after `.gds-themed-icon`.
    #[prop(into, optional)]
    class: Classes,
) -> impl IntoView {
    if zgui::view::current_host().is_some() {
        crate::ui::styles::install_ui_stylesheets();
        zgui::view::install_stylesheet(THEMED_ICON_SHEET, THEMED_ICON_CSS);
    }

    let size_px = format!("{size:.1}px");
    let fetch_path = path.clone();
    let fetch_effect = RenderEffect::new(move |_| {
        if let Some(gds) = Gds::try_current() {
            let _ = gds.ui().icon_theme().ensure_local_asset(&fetch_path, size);
        }
    });
    let _fetch_effect = StoredValue::new_local(fetch_effect);
    let active_trigger: StoredValue<Option<Arc<ArcTrigger>>> = StoredValue::new(None);
    let asset = Memo::new(move |_| {
        let Some(gds) = Gds::try_current() else {
            let _ = active_trigger.try_update_value(|slot| *slot = None);
            return None;
        };
        let (state, trigger) = gds.ui().icon_theme().read_local_asset(&path, size);
        let _ = active_trigger.try_update_value(|slot| *slot = Some(trigger));
        state
    });

    view! {
        box(
            class = "gds-themed-icon",
            class = class,
            style:width = size_px.clone(),
            style:height = size_px.clone(),
            a11y:hidden = true,
        ) {
            {move || match asset.get() {
                Some(DecodedAsset::Raster(bytes)) => Either::Left(
                    view! {
                        image(
                            class = "gds-themed-icon__img",
                            src = {Some(bytes.url())},
                            a11y:hidden = true,
                        )
                    }
                    .into_view(),
                ),
                Some(DecodedAsset::SymbolicSvg(svg)) => Either::Right(Either::Left(
                    view! {
                        vector(
                            class = "gds-icon",
                            var:--gds-icon-size = size_px.clone(),
                            prop:svg = PropValue::from(svg),
                            a11y:hidden = true,
                        )
                    }
                    .into_view(),
                )),
                Some(DecodedAsset::Loading | DecodedAsset::Failed) | None => {
                    Either::Right(Either::Right(match fallback {
                        Some(name) => Either::Left(view! { Icon(name = name, size = size) }.into_view()),
                        None => Either::Right(AnyView::new(())),
                    }))
                }
            }}
        }
    }
}

/// Renders a system Icon Theme icon with an optional Lucide fallback (keeping the leading icon slot
/// empty when neither the active icon theme nor a fallback resolves).
#[component]
pub fn OptionalThemedIcon(
    /// FreeDesktop icon theme name.
    name: SharedString,
    /// Optional explicit Lucide fallback when the theme does not provide `name`.
    #[prop(optional)]
    fallback: Option<IconName>,
    /// Square icon side length in logical CSS pixels.
    #[prop(default = crate::appearance::tokens::ICON_SIZE)]
    size: f32,
) -> impl IntoView {
    if zgui::view::current_host().is_some() {
        crate::ui::styles::install_ui_stylesheets();
        zgui::view::install_stylesheet(THEMED_ICON_SHEET, THEMED_ICON_CSS);
    }

    let size_px = format!("{size:.1}px");
    let candidates = IconCandidates::from(name);
    let resolved_fallback = resolve_lucide_icon(&candidates.0).or(fallback);

    let target = Memo::new(move |_| {
        Gds::try_current().and_then(|gds| {
            gds.ui()
                .icon_theme()
                .resolve_icon(&candidates, size, IconStyle::Color)
        })
    });
    let fetch_effect = RenderEffect::new(move |_| {
        if let Some((_, icon)) = target.get()
            && let Some(gds) = Gds::try_current()
        {
            let _ = gds.ui().icon_theme().ensure_asset(&icon, size);
        }
    });
    let _fetch_effect = StoredValue::new_local(fetch_effect);
    let active_trigger: StoredValue<Option<Arc<ArcTrigger>>> = StoredValue::new(None);
    let asset = Memo::new(move |_| {
        let Some((_, icon)) = target.get() else {
            let _ = active_trigger.try_update_value(|slot| *slot = None);
            return None;
        };
        let Some(gds) = Gds::try_current() else {
            let _ = active_trigger.try_update_value(|slot| *slot = None);
            return None;
        };
        let (state, trigger) = gds.ui().icon_theme().read_asset(&icon, size);
        let _ = active_trigger.try_update_value(|slot| *slot = Some(trigger));
        state
    });

    view! {
        box(
            class = "gds-themed-icon",
            style:width = size_px.clone(),
            style:height = size_px.clone(),
            a11y:hidden = true,
        ) {
            {move || match asset.get() {
                Some(DecodedAsset::Raster(bytes)) => Either::Left(
                    view! {
                        image(
                            class = "gds-themed-icon__img",
                            src = {Some(bytes.url())},
                            a11y:hidden = true,
                        )
                    }
                    .into_view(),
                ),
                Some(DecodedAsset::SymbolicSvg(svg)) => Either::Right(Either::Left(
                    view! {
                        vector(
                            class = "gds-icon",
                            var:--gds-icon-size = size_px.clone(),
                            prop:svg = PropValue::from(svg),
                            a11y:hidden = true,
                        )
                    }
                    .into_view(),
                )),
                Some(DecodedAsset::Loading | DecodedAsset::Failed) | None => {
                    Either::Right(Either::Right(match resolved_fallback {
                        Some(icon_name) => {
                            Either::Left(view! { Icon(name = icon_name, size = size) }.into_view())
                        }
                        None => Either::Right(AnyView::new(())),
                    }))
                }
            }}
        }
    }
}
