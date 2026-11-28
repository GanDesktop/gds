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
    sync::Arc,
    time::Duration,
};

use notify::{Event, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Owner, RwSignal, Signal, spawn_local};
use zgui::vocab::{PropValue, SharedString};
use zgui::{component, css, view};
use zgui_image::ImageBytes;

use crate::app::{Gds, Tasks};
use crate::appearance::icon_theme::{
    IconFormat, IconStyle, IconThemeIndex, ResolvedIcon, Source as IconThemeSource,
    detect_system_icon_theme, system_theme_watch_paths,
};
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
}

#[derive(Clone)]
enum DecodedAsset {
    Loading,
    Raster(ImageBytes),
    SymbolicSvg(SharedString),
    Failed,
}

#[derive(Clone)]
struct AssetSlot {
    state: RwSignal<DecodedAsset, LocalStorage>,
}

struct RegistryInner {
    owner: Owner,
    tasks: Tasks,
    source: RwSignal<IconThemeSource, LocalStorage>,
    enabled: RwSignal<bool, LocalStorage>,
    revision: RwSignal<u64, LocalStorage>,
    index: RefCell<Option<Arc<IconThemeIndex>>>,
    pinned_theme: RefCell<Option<String>>,
    watcher_started: Cell<bool>,
    loading_index: Cell<bool>,
    refresh_queued: Cell<bool>,
    assets: RefCell<HashMap<AssetKey, AssetSlot>>,
    lru: RefCell<VecDeque<AssetKey>>,
}

/// Shared UI-thread icon theme lookup and decoded-asset cache registry.
#[derive(Clone)]
pub struct IconThemeRegistry(Rc<RegistryInner>);

impl IconThemeRegistry {
    pub(crate) fn new(owner: Owner, tasks: Tasks) -> Self {
        owner.with(|| {
            Self(Rc::new(RegistryInner {
                owner: owner.clone(),
                tasks,
                source: RwSignal::new_local(IconThemeSource::default()),
                enabled: RwSignal::new_local(true),
                revision: RwSignal::new_local(0),
                index: RefCell::new(None),
                pinned_theme: RefCell::new(None),
                watcher_started: Cell::new(false),
                loading_index: Cell::new(false),
                refresh_queued: Cell::new(false),
                assets: RefCell::new(HashMap::new()),
                lru: RefCell::new(VecDeque::new()),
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
            }
            IconThemeSource::System => {
                *self.0.pinned_theme.borrow_mut() = None;
                self.ensure_watcher();
                self.refresh();
            }
            IconThemeSource::Custom(name) => {
                *self.0.pinned_theme.borrow_mut() = Some(name);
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
        self.0.loading_index.set(false);
        self.0.refresh_queued.set(false);
        *self.0.index.borrow_mut() = Some(index);
        self.clear_assets();
        self.bump_revision();
    }

    /// Re-detects the active theme and asynchronously rebuilds the index if it changed.
    pub fn refresh(&self) {
        if matches!(self.0.source.get_untracked(), IconThemeSource::Lucide) {
            return;
        }
        if self.0.loading_index.replace(true) {
            self.0.refresh_queued.set(true);
            return;
        }
        let pinned = self.0.pinned_theme.borrow().clone();
        let current_name = self
            .0
            .index
            .borrow()
            .as_ref()
            .map(|idx| idx.theme_name().to_owned());
        let weak = Rc::downgrade(&self.0);
        let scope = self.0.tasks.scope();
        let owner = self.0.owner.clone();
        let task = scope.spawn_blocking_named("Load desktop icon theme index", move || {
            let target = pinned.unwrap_or_else(detect_system_icon_theme);
            if current_name.as_deref() == Some(target.as_str()) {
                return None;
            }
            Some(Arc::new(IconThemeIndex::load(&target)))
        });
        owner.with(|| {
            drop(spawn_local(async move {
                let outcome = task.await;
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let registry = Self(inner);
                registry.0.loading_index.set(false);
                if let Ok(Some(next_index)) = outcome {
                    *registry.0.index.borrow_mut() = Some(next_index);
                    registry.clear_assets();
                    registry.bump_revision();
                }
                if registry.0.refresh_queued.replace(false) {
                    registry.refresh();
                }
            }));
        });
    }

    /// Starts following the active desktop icon theme (detects initial theme, loads the
    /// index in the background, and watches desktop configuration files for live updates).
    pub fn follow_system(&self) {
        self.apply_source(IconThemeSource::System);
    }

    fn ensure_watcher(&self) {
        if self.0.watcher_started.replace(true) {
            return;
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        self.start_config_watcher();
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn start_config_watcher(&self) {
        let watch_paths = system_theme_watch_paths();
        if watch_paths.is_empty() {
            return;
        }
        let target_files: HashSet<PathBuf> = watch_paths.iter().cloned().collect();
        let mut parent_dirs: Vec<PathBuf> = Vec::new();
        for path in &watch_paths {
            if let Some(parent) = path.parent()
                && parent.is_dir()
                && !parent_dirs.iter().any(|existing| existing == parent)
            {
                parent_dirs.push(parent.to_path_buf());
            }
        }
        if parent_dirs.is_empty() {
            return;
        }
        let (tx, mut rx) = mpsc::channel::<()>(8);
        let cancel = self.0.tasks.scope().token();
        let scope = self.0.tasks.scope();
        drop(
            scope.spawn_named("Watch icon theme configuration", async move {
                let mut watcher = match notify::recommended_watcher(move |res: Result<Event, _>| {
                    if let Ok(event) = res
                        && event.paths.iter().any(|path| target_files.contains(path))
                    {
                        let _ = tx.try_send(());
                    }
                }) {
                    Ok(watcher) => watcher,
                    Err(error) => {
                        tracing::debug!(%error, "icon theme config watcher unavailable");
                        return;
                    }
                };
                for dir in &parent_dirs {
                    let _ = watcher.watch(dir, RecursiveMode::NonRecursive);
                }
                cancel.cancelled().await;
                drop(watcher);
            }),
        );

        let weak = Rc::downgrade(&self.0);
        self.0.owner.with(|| {
            drop(spawn_local(async move {
                while rx.recv().await.is_some() {
                    tokio::time::sleep(WATCH_DEBOUNCE).await;
                    while rx.try_recv().is_ok() {}
                    let Some(inner) = weak.upgrade() else {
                        return;
                    };
                    let registry = Self(inner);
                    if registry.0.pinned_theme.borrow().is_none() {
                        registry.refresh();
                    }
                }
            }));
        });
    }

    fn clear_assets(&self) {
        self.0.assets.borrow_mut().clear();
        self.0.lru.borrow_mut().clear();
    }

    fn bump_revision(&self) {
        self.0.revision.update(|rev| *rev = rev.wrapping_add(1));
    }

    /// Reactively resolves `candidates` and returns the cached/in-flight decoded asset state.
    fn lookup_asset(
        &self,
        candidates: &IconCandidates,
        logical_size: f32,
        style: IconStyle,
    ) -> Option<DecodedAsset> {
        if !self.0.enabled.get()
            || matches!(self.0.source.get(), IconThemeSource::Lucide)
            || candidates.is_empty()
        {
            return None;
        }
        let _rev = self.0.revision.get();
        let index = self.0.index.borrow().clone()?;
        let wanted_size = logical_size.round().clamp(16.0, 256.0) as u32;
        let resolved = index.resolve_first(&candidates.0, wanted_size, 1, style)?;
        let slot = self.request_asset(&resolved, logical_size);
        Some(slot.state.get())
    }

    fn request_asset(&self, resolved: &ResolvedIcon, logical_size: f32) -> AssetSlot {
        let key = if resolved.is_symbolic && resolved.format == IconFormat::Svg {
            AssetKey::SymbolicSvg(resolved.path.clone())
        } else {
            AssetKey::Raster {
                path: resolved.path.clone(),
                raster_px: decode::bucket_raster_px(logical_size),
            }
        };

        if let Some(slot) = self.0.assets.borrow().get(&key).cloned() {
            return slot;
        }

        let state = self
            .0
            .owner
            .with(|| RwSignal::new_local(DecodedAsset::Loading));
        let slot = AssetSlot { state };
        {
            let mut assets = self.0.assets.borrow_mut();
            let mut lru = self.0.lru.borrow_mut();
            while lru.len() >= MAX_CACHED_ASSETS {
                if let Some(evicted) = lru.pop_front() {
                    assets.remove(&evicted);
                }
            }
            assets.insert(key.clone(), slot.clone());
            lru.push_back(key.clone());
        }

        let path = resolved.path.clone();
        let format = resolved.format;
        let is_symbolic = resolved.is_symbolic;
        let raster_px = decode::bucket_raster_px(logical_size);
        let weak = Rc::downgrade(&self.0);
        let scope = self.0.tasks.scope();
        let owner = self.0.owner.clone();

        let job = scope.spawn_blocking_named("Decode themed icon", move || {
            if is_symbolic && format == IconFormat::Svg {
                decode::decode_symbolic_svg(&path)
                    .map_or(DecodedAsset::Failed, DecodedAsset::SymbolicSvg)
            } else {
                decode::decode_raster_icon(&path, format, raster_px)
                    .map_or(DecodedAsset::Failed, DecodedAsset::Raster)
            }
        });

        owner.with(|| {
            drop(spawn_local(async move {
                let decoded = job.await.unwrap_or(DecodedAsset::Failed);
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let target_signal = inner
                    .assets
                    .borrow()
                    .get(&key)
                    .map(|existing| existing.state);
                if let Some(signal) = target_signal {
                    signal.set(decoded);
                }
            }));
        });

        slot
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

    view! {
        box(
            class = "gds-themed-icon",
            class = class,
            style:width = size_px.clone(),
            style:height = size_px.clone(),
            {..semantics},
            {..attrs},
        ) {
            {move || {
                let names = candidates.get();
                let asset = Gds::try_current()
                    .and_then(|gds| gds.ui().icon_theme().lookup_asset(&names, size, icon_style));
                match asset {
                    Some(DecodedAsset::Raster(bytes)) => AnyView::new(view! {
                        image(
                            class = "gds-themed-icon__img",
                            src = {Some(bytes.url())},
                            a11y:hidden = true,
                        )
                    }),
                    Some(DecodedAsset::SymbolicSvg(svg)) => AnyView::new(view! {
                        vector(
                            class = "gds-icon",
                            var:--gds-icon-size = size_px.clone(),
                            prop:svg = PropValue::from(svg),
                            a11y:hidden = true,
                        )
                    }),
                    Some(DecodedAsset::Loading | DecodedAsset::Failed) | None => {
                        let lucide = resolve_lucide_icon(&names.0);
                        let resolved_name = Signal::derive_local(move || {
                            lucide.unwrap_or_else(|| fallback.get())
                        });
                        AnyView::new(view! {
                            Icon(name = resolved_name, size = size)
                        })
                    }
                }
            }}
        }
    }
}
