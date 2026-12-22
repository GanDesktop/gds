//! Standalone properties windows, window registry, and async `Properties` inspection state.

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::{Rc, Weak},
    sync::Arc,
};

use gds::app::Gds;
use gds::i18n;
use gds::service::file_inspection::{ExternalThumbnailers, Request};
use gds::service::file_tags;
use gds::service::task_manager::{Owner as TaskOwner, Scope};
use gds::ui::button::{ButtonProps, ButtonVariant};
use gds::ui::file_inspection::{Cache, Options, State as InspectionState};
use gds::ui::frame::FrameProps;
use gds::ui::window::{TitleBarProps, workspace_options};
use gds::ui::{
    DescriptionListProps, DescriptionSize, DescriptionValueAlign, EmptyStateProps, IconName,
    Shortcut, SpinnerProps,
};
#[cfg(test)]
use tokio_util::sync::CancellationToken;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Owner, RenderEffect, RwSignal, on_cleanup_local, spawn_local};
use zgui::runtime::{WindowHandle, try_use_windows};
use zgui::view;
use zgui::view::{Either, EventCx, events};
use zgui::vocab::{Key, Modifiers, NamedKey};

use crate::entities::file::{
    directory::{self, Entry, EntryKind},
    ui::FileIcon,
};
use crate::entities::preferences;

use super::super::thumbnailers::{self, ThumbnailerLoader, ThumbnailerTarget};
use super::install_details_stylesheet;
use super::summary::{
    base_rows, comment_section, details_content_view, details_hero_view, details_stage_icon_view,
    details_stage_media_view, fact_rows, tags_section,
};

/// The application host shares this path index across desktop commands and browser windows.
#[derive(Clone, Default)]
pub(crate) struct PropertiesWindows(pub(super) Rc<RefCell<HashMap<PathBuf, Weak<PropertyWindow>>>>);

pub(super) struct PropertyWindow {
    path: PathBuf,
    windows: Weak<RefCell<HashMap<PathBuf, Weak<PropertyWindow>>>>,
    pub(super) handle: OnceCell<WindowHandle>,
    pending_activation: RefCell<Option<String>>,
}

impl Drop for PropertyWindow {
    fn drop(&mut self) {
        if let Some(windows) = self.windows.upgrade() {
            let mut entries = windows.borrow_mut();
            if entries
                .get(&self.path)
                .is_some_and(|entry| std::ptr::eq(entry.as_ptr(), self))
            {
                entries.remove(&self.path);
            }
        }
    }
}

impl PropertiesWindows {
    pub(crate) fn open(&self, paths: Vec<PathBuf>, startup_id: &str) {
        let mut token = (!startup_id.is_empty()).then_some(startup_id);
        let mut seen = HashSet::new();
        for path in paths {
            if seen.insert(path.clone()) {
                self.open_one(path, token.take());
            }
        }
    }

    fn open_one(&self, path: PathBuf, token: Option<&str>) {
        let existing = self.0.borrow().get(&path).and_then(Weak::upgrade);
        if let Some(entry) = existing {
            if let Some(handle) = entry.handle.get().filter(|handle| handle.is_open()) {
                if let Some(token) = token {
                    gds::ui::window::activate_with_token(handle, token);
                }
                handle.focus();
            } else if let Some(token) = token {
                entry.pending_activation.replace(Some(token.to_owned()));
            }
            return;
        }
        let Some(windows) = try_use_windows() else {
            return;
        };
        let title = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| path.display().to_string());
        let registration = Rc::new(PropertyWindow {
            path: path.clone(),
            windows: Rc::downgrade(&self.0),
            handle: OnceCell::new(),
            pending_activation: RefCell::default(),
        });
        self.0
            .borrow_mut()
            .insert(path, Rc::downgrade(&registration));
        let mut pending = Some(registration.clone());
        let mut options = workspace_options(title.clone(), None)
            .with_size(420.0, 640.0)
            .with_min_size(360.0, 420.0);
        if let Some(token) = token {
            options = options.with_activation_token(token.to_owned());
        }

        let handle = windows.open(options, move || {
            let registration = pending.take().expect("one mount per properties window");
            if let Some(token) = registration.pending_activation.take() {
                gds::ui::window::activate_with_token(&use_window(), &token);
            }
            let gds = Gds::current();
            let _ = gds.appearance().install_window_sheet();
            let scope = gds.tasks().owner_scope("Properties window");
            install_details_stylesheet();
            let props = Properties::new(registration.path.clone(), scope);
            on_cleanup_local(move || drop(registration));
            let title_text = title.clone();
            let root_ref = NodeRef::new();
            let close_win = try_use_window();
            let ctrl_w = Shortcut::new(Key::character("w"), Modifiers::CONTROL);

            if let Some(clock) = zgui::view::Timers::current() {
                let focus_root = root_ref;
                drop(clock.request_frame(move |_| {
                    if focus_root.is_bound() {
                        focus_root.focus();
                    }
                }));
            }

            let props_body = props.view(false);
            view! {
                box(
                    node_ref = root_ref,
                    class = "gds-files-properties-root",
                    tabindex = Focus::Sequential,
                    on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                        if ev.repeat {
                            return;
                        }
                        let is_esc = ev.key == Key::Named(NamedKey::Escape) && ev.modifiers.is_empty();
                        let is_ctrl_w = ctrl_w.matches(&ev.key, ev.modifiers)
                            || ctrl_w.matches(&ev.key_without_modifiers, ev.modifiers);
                        if (is_esc || is_ctrl_w)
                            && let Some(ref win) = close_win
                        {
                            win.close();
                            ev.prevent_default();
                            ev.stop_propagation();
                        }
                    },
                ) {
                    Frame(without_sidebar = true) {
                        TitleBar(title = title_text) {}
                        {props_body}
                    }
                }
            }
        });

        registration
            .handle
            .set(handle)
            .expect("one handle per properties window");
    }
}

#[derive(Clone)]
pub(super) enum EntryState {
    Loading,
    Ready(Entry),
    Failed(String),
}

pub(super) struct PropertiesInner {
    owner: Owner,
    owns_cache: bool,
    path: PathBuf,
    scope: Scope,
    pub(super) cache: Cache,
    pub(super) cache_revision: RwSignal<u64, LocalStorage>,
    pub(super) entry: RwSignal<EntryState, LocalStorage>,
    tags: RwSignal<Option<Result<Vec<String>, String>>, LocalStorage>,
    extended_metadata: RwSignal<file_tags::ExtendedMetadata, LocalStorage>,
    comment: RwSignal<Option<Result<Option<String>, String>>, LocalStorage>,
    description_version: RwSignal<u64, LocalStorage>,
    tags_enabled: bool,
}

impl PropertiesInner {
    fn reconfigure_cache(&self, options: Options) {
        self.cache.reconfigure(options);
        let _ = self
            .cache_revision
            .try_update(|rev| *rev = rev.wrapping_add(1));
    }
}

impl Drop for PropertiesInner {
    fn drop(&mut self) {
        if self.owns_cache {
            self.cache.retire();
        }
        self.owner.cleanup();
    }
}

#[derive(Clone)]
pub(crate) struct Properties(pub(super) Rc<PropertiesInner>);

struct PropertiesThumbnailerHost {
    inner: Rc<PropertiesInner>,
    preferences: preferences::Service,
    external_thumbnailers: Rc<RefCell<Option<Arc<ExternalThumbnailers>>>>,
    in_flight: Rc<RefCell<Option<TaskOwner>>>,
    generation: Rc<Cell<u64>>,
}

impl ThumbnailerTarget for PropertiesThumbnailerHost {
    fn external_thumbnailers(&self) -> &RefCell<Option<Arc<ExternalThumbnailers>>> {
        &self.external_thumbnailers
    }

    fn external_thumbnailer_probe(&self) -> &RefCell<Option<TaskOwner>> {
        &self.in_flight
    }

    fn external_thumbnailer_gen(&self) -> &Cell<u64> {
        &self.generation
    }

    fn thumbnailer_scope(&self) -> Scope {
        self.inner.scope.clone()
    }

    fn thumbnailer_owner(&self) -> &Owner {
        &self.inner.owner
    }

    fn thumbnailer_preferences(&self) -> &preferences::Service {
        &self.preferences
    }

    fn apply_external_thumbnailers(
        &self,
        preferences: &preferences::Preferences,
        external: Option<Arc<ExternalThumbnailers>>,
    ) {
        self.inner
            .reconfigure_cache(preferences.files.preview.cache_options_with(external));
    }
}

impl Properties {
    pub(super) fn dispose(&self) {
        if self.0.owns_cache {
            self.0.cache.retire();
        }
        self.0.owner.cleanup();
    }

    pub(crate) fn new(path: PathBuf, scope: Scope) -> Self {
        Self::new_with_shared_loader(path, scope, thumbnailers::default_loader())
    }

    #[cfg(test)]
    pub(super) fn new_with_thumbnailer_loader<F, Fut>(
        path: PathBuf,
        scope: Scope,
        loader: F,
    ) -> Self
    where
        F: Fn(bool, Option<PathBuf>, CancellationToken) -> Fut + 'static,
        Fut: std::future::Future<Output = Option<ExternalThumbnailers>> + Send + 'static,
    {
        let loader: Rc<ThumbnailerLoader> = Rc::new(move |_scope, use_bwrap, bwrap, cancel| {
            let fut = loader(use_bwrap, bwrap, cancel);
            Box::pin(async move { Ok(fut.await) })
        });
        Self::new_with_shared_loader(path, scope, loader)
    }

    fn new_with_shared_loader(path: PathBuf, scope: Scope, loader: Rc<ThumbnailerLoader>) -> Self {
        let preferences = preferences::Service::current();
        let initial_prefs = preferences.snapshot();
        let owner = Owner::current().map_or_else(Owner::new, |parent| parent.child());
        let cache = owner
            .with(|| Cache::with_scope(scope.clone(), initial_prefs.files.preview.cache_options()));
        let props =
            Self::new_with_cache(owner, path, cache, scope, initial_prefs.tags.enabled, true);
        props.bind_thumbnailer_preferences(preferences, initial_prefs, loader);
        props
    }

    pub(super) fn new_with_cache(
        owner: Owner,
        path: PathBuf,
        cache: Cache,
        scope: Scope,
        tags_enabled: bool,
        owns_cache: bool,
    ) -> Self {
        let inner = owner.with(|| {
            Rc::new(PropertiesInner {
                owner: owner.clone(),
                owns_cache,
                path,
                scope,
                cache,
                cache_revision: RwSignal::new_local(0),
                entry: RwSignal::new_local(EntryState::Loading),
                tags: RwSignal::new_local(None),
                extended_metadata: RwSignal::new_local(file_tags::ExtendedMetadata::default()),
                comment: RwSignal::new_local(None),
                description_version: RwSignal::new_local(0),
                tags_enabled,
            })
        });
        let props = Self(inner);
        props.observe_mime_reload();
        props.reload();
        props
    }

    fn bind_thumbnailer_preferences(
        &self,
        preferences: preferences::Service,
        initial_prefs: preferences::Preferences,
        loader: Rc<ThumbnailerLoader>,
    ) {
        let owner = self.0.owner.clone();
        let external_thumbnailers: Rc<RefCell<Option<Arc<ExternalThumbnailers>>>> =
            Rc::new(RefCell::new(None));
        let in_flight: Rc<RefCell<Option<TaskOwner>>> = Rc::new(RefCell::new(None));
        let generation: Rc<Cell<u64>> = Rc::new(Cell::new(0));

        let in_flight_cleanup = Rc::clone(&in_flight);
        let cache_cleanup = self.0.cache.clone();
        owner.with(|| {
            on_cleanup_local(move || {
                drop(in_flight_cleanup.borrow_mut().take());
                cache_cleanup.retire();
            });
        });

        let sync_external = {
            let weak = Rc::downgrade(&self.0);
            let preferences = preferences.clone();
            let external_thumbnailers = Rc::clone(&external_thumbnailers);
            let in_flight = Rc::clone(&in_flight);
            let generation = Rc::clone(&generation);
            move |prefs: &preferences::Preferences| {
                let make_host = {
                    let weak = Weak::clone(&weak);
                    let preferences = preferences.clone();
                    let external_thumbnailers = Rc::clone(&external_thumbnailers);
                    let in_flight = Rc::clone(&in_flight);
                    let generation = Rc::clone(&generation);
                    move || {
                        weak.upgrade().map(|inner| PropertiesThumbnailerHost {
                            inner,
                            preferences: preferences.clone(),
                            external_thumbnailers: Rc::clone(&external_thumbnailers),
                            in_flight: Rc::clone(&in_flight),
                            generation: Rc::clone(&generation),
                        })
                    }
                };
                let Some(host) = make_host() else {
                    return;
                };
                thumbnailers::sync_external_thumbnailers(&host, prefs, &loader, make_host);
            }
        };

        if initial_prefs.thumbnailers.enabled {
            sync_external(&initial_prefs);
        }

        let previous = RefCell::new(initial_prefs);
        let weak = Rc::downgrade(&self.0);
        let pref_state = preferences.state();
        owner.with(|| {
            let pref_fx = RenderEffect::new(move |_| {
                let current = pref_state.get();
                let prior = previous.replace(current.clone());
                if prior.thumbnailers != current.thumbnailers {
                    sync_external(&current);
                } else if prior.files.preview != current.files.preview
                    && let Some(inner) = weak.upgrade()
                {
                    let external = external_thumbnailers.borrow().clone();
                    inner.reconfigure_cache(current.files.preview.cache_options_with(external));
                }
            });
            on_cleanup_local(move || drop(pref_fx));
        });
    }

    pub(super) fn from_entry(
        owner: Owner,
        entry: Entry,
        cache: Cache,
        scope: Scope,
        tags_enabled: bool,
    ) -> Self {
        let path = entry.path.clone();
        let is_file = entry.kind == EntryKind::File;
        let is_symlink = entry.kind == EntryKind::SymbolicLink;
        let generation = entry.mime_generation.clone();
        let missing_mime = entry
            .details
            .display_content()
            .and_then(|content| content.mime.as_ref())
            .filter(|mime| !generation.descriptions().is_cached(mime))
            .cloned();
        let inner = owner.with(|| {
            Rc::new(PropertiesInner {
                owner: owner.clone(),
                owns_cache: false,
                path,
                scope,
                cache,
                cache_revision: RwSignal::new_local(0),
                entry: RwSignal::new_local(EntryState::Ready(entry)),
                tags: RwSignal::new_local(None),
                extended_metadata: RwSignal::new_local(file_tags::ExtendedMetadata::default()),
                comment: RwSignal::new_local(None),
                description_version: RwSignal::new_local(0),
                tags_enabled,
            })
        });
        let props = Self(inner);
        props.observe_mime_reload();
        if let Some(mime) = missing_mime {
            props.load_description(generation, mime);
        }
        if is_file {
            props.load_extended_metadata();
        }
        if cfg!(target_os = "linux") && !is_symlink {
            props.load_comment();
        }
        if tags_enabled {
            props.load_tags();
        }
        props
    }

    fn observe_mime_reload(&self) {
        let weak = Rc::downgrade(&self.0);
        self.0.owner.with(|| {
            directory::MimeCatalog::observe_reload(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.cache.invalidate(&inner.path);
                    Self(inner).reload();
                }
            })
        });
    }

    fn reload(&self) {
        let _ = self.0.entry.try_set(EntryState::Loading);
        let weak = Rc::downgrade(&self.0);
        let path = self.0.path.clone();
        let catalog = directory::MimeCatalog::current();
        let generation = catalog.snapshot();
        let preferred_locale = Gds::try_current().map(|gds| gds.i18n().language().locale());
        let requested = generation.clone();
        let task = self
            .0
            .scope
            .spawn_blocking_named("Inspect item properties", move || {
                Entry::inspect_with_locale(&generation, &path, preferred_locale)
                    .map_err(|err| err.to_string())
            });
        self.0.owner.with(|| {
            drop(spawn_local(async move {
                let result = task
                    .await
                    .map_err(|err| err.to_string())
                    .and_then(std::convert::identity);
                if !requested.same(&catalog.snapshot()) {
                    return;
                }
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let target = Self(inner);
                match result {
                    Ok(entry) => {
                        let is_file = entry.kind == EntryKind::File;
                        let is_symlink = entry.kind == EntryKind::SymbolicLink;
                        let _ = target.0.entry.try_set(EntryState::Ready(entry));
                        if is_file {
                            target.load_extended_metadata();
                        }
                        if cfg!(target_os = "linux") && !is_symlink {
                            target.load_comment();
                        }
                        if target.0.tags_enabled {
                            target.load_tags();
                        }
                    }
                    Err(message) => {
                        let _ = target.0.entry.try_set(EntryState::Failed(message));
                    }
                }
            }));
        });
    }

    fn load_extended_metadata(&self) {
        let weak = Rc::downgrade(&self.0);
        let path = self.0.path.clone();
        let task = self
            .0
            .scope
            .spawn_blocking_named("Read file extended metadata", move || {
                file_tags::read_extended_metadata(&path)
            });
        self.0.owner.with(|| {
            drop(spawn_local(async move {
                let Ok(metadata) = task.await else {
                    return;
                };
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let _ = inner.extended_metadata.try_set(metadata);
            }));
        });
    }

    fn load_comment(&self) {
        let weak = Rc::downgrade(&self.0);
        let path = self.0.path.clone();
        let task = self
            .0
            .scope
            .spawn_blocking_named("Read file comment", move || {
                file_tags::read_comment(&path).map_err(|err| err.to_string())
            });
        self.0.owner.with(|| {
            drop(spawn_local(async move {
                let result = task
                    .await
                    .map_err(|err| err.to_string())
                    .and_then(std::convert::identity);
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let _ = inner.comment.try_set(Some(result));
            }));
        });
    }

    fn load_tags(&self) {
        let weak = Rc::downgrade(&self.0);
        let path = self.0.path.clone();
        let task = self
            .0
            .scope
            .spawn_blocking_named("Read properties tags", move || {
                file_tags::read(&path).map_err(|err| err.to_string())
            });
        self.0.owner.with(|| {
            drop(spawn_local(async move {
                let result = task
                    .await
                    .map_err(|err| err.to_string())
                    .and_then(std::convert::identity);
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let _ = inner.tags.try_set(Some(result));
            }));
        });
    }

    fn load_description(&self, generation: directory::MimeGeneration, mime: Arc<str>) {
        let weak = Rc::downgrade(&self.0);
        let task = self
            .0
            .scope
            .spawn_blocking_named("Load MIME description", move || {
                generation.descriptions().preload_one(&mime)
            });
        self.0.owner.with(|| {
            drop(spawn_local(async move {
                let Ok(true) = task.await else {
                    return;
                };
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let _ = inner
                    .description_version
                    .try_update(|version| *version = version.wrapping_add(1));
            }));
        });
    }

    pub(super) fn view(&self, panel_chrome: bool) -> AnyView {
        install_details_stylesheet();
        let entry_sig = self.0.entry;
        let desc_ver = self.0.description_version;
        let cache_rev = self.0.cache_revision;
        let props = self.clone();
        let class_name = if panel_chrome {
            "gds-files-details"
        } else {
            "gds-files-properties-window"
        };
        let fallback_name = self
            .0
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.0.path.display().to_string());

        AnyView::new(view! {
            column(class = class_name) {
                {move || match entry_sig.try_get().unwrap_or(EntryState::Loading) {
                    EntryState::Loading => {
                        let hero = details_hero_view(
                            details_stage_icon_view(
                                FileIcon::plain(IconName::Folder),
                                gds::ui::IconCandidates::empty(),
                                true,
                            ),
                            &fallback_name,
                            panel_chrome,
                        );
                        let loading_text = i18n::text("loading");
                        let body = AnyView::new(view! {
                            EmptyState(
                                media = AnyView::new(view! {
                                    Spinner(size = 24.0, label = loading_text.clone())
                                }),
                                description = loading_text,
                                class = "gds-files-properties-state",
                            )
                        });
                        Either::Left(Either::Left(details_content_view(hero, body)))
                    }
                    EntryState::Failed(message) => {
                        let retry_props = props.clone();
                        let hero = details_hero_view(
                            details_stage_icon_view(
                                FileIcon::plain(IconName::CircleAlert),
                                gds::ui::IconCandidates::empty(),
                                false,
                            ),
                            &fallback_name,
                            panel_chrome,
                        );
                        let body = AnyView::new(view! {
                            EmptyState(
                                description = message,
                                action = AnyView::new(view! {
                                    Button(
                                        variant = ButtonVariant::Outline,
                                        on:click = move |_| retry_props.reload(),
                                    ) {{i18n::text("retry")}}
                                }),
                                class = "gds-files-properties-state",
                            )
                        });
                        Either::Left(Either::Right(details_content_view(hero, body)))
                    }
                    EntryState::Ready(entry) => {
                        let _ = desc_ver.try_get();
                        let _ = cache_rev.try_get();
                        let cache = props.0.cache.clone();
                        let source = entry.inspection_source();
                        let snap = cache.request(&source, Request::Metadata);
                        let metadata_ref = match &snap.metadata {
                            InspectionState::Ready(meta) => Some(meta.as_ref()),
                            _ => None,
                        };
                        let icon = FileIcon::for_entry(&entry);
                        let candidates = FileIcon::candidates_for_entry(&entry);
                        let is_dir = FileIcon::is_directory(&entry);
                        let stage = if let Some(thumb_src) = entry
                            .desktop_icon_source(&cache)
                            .or_else(|| entry.thumbnail_source(&cache))
                        {
                            details_stage_media_view(
                                cache,
                                thumb_src,
                                icon,
                                candidates,
                                is_dir,
                            )
                        } else {
                            details_stage_icon_view(icon, candidates, is_dir)
                        };
                        let hero = details_hero_view(stage, entry.label(), panel_chrome);

                        let extended = props.0.extended_metadata.try_get().unwrap_or_default();
                        let mut all_rows = base_rows(&entry, extended);
                        if let Some(meta) = metadata_ref {
                            all_rows.extend(fact_rows(meta));
                        }
                        let comment_view = comment_section(entry.kind, props.0.comment);
                        let tags_view =
                            tags_section(props.0.tags_enabled, entry.kind, props.0.tags);
                        let body = AnyView::new(view! {
                            DescriptionList(size = DescriptionSize::Sm, align = DescriptionValueAlign::End) {
                                {all_rows}
                            }
                            {comment_view}
                            {tags_view}
                        });

                        Either::Right(details_content_view(hero, body))
                    }
                }}
            }
        })
    }
}
