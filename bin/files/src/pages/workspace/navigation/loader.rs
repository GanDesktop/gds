//! Directory streaming loads, collection loaders, place metadata inspection, and abort cleanup.

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use gds::service::task_manager::Scope;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use zgui::reactive::spawn_local;

use super::super::{
    projection::{
        capabilities::LocationCapabilities,
        rows::{self, Loaded, Rows, sync_pinned_navigation},
    },
    state::{
        context::Context,
        model::{Contents, Tab},
    },
};
use super::{
    archive::ArchiveLoader,
    enrichment::EnrichmentRunner,
    remote::RemoteLoader,
    tabs::{Navigator, fallback_network},
};
use crate::{
    entities::{
        file::directory,
        location::{
            Location,
            navigation::{LoadOutcome, LoadRequest, PartialLoadOutcome},
            volumes,
        },
        tags,
    },
    features::file_operations::recycle,
    shared::{i18n, lib::selection::SelectionBacking},
};

pub(super) fn apply_aborted_load(tab: &mut Tab, request: &LoadRequest) -> bool {
    if !tab.navigation.is_current_request(request) {
        return false;
    }
    tab.navigation.cancel_pending();
    tab.clear_load_work(request.id());
    true
}

pub(super) fn clear_aborted_load(ctx: &Context, id: u64, request: &LoadRequest) -> bool {
    let cleared = {
        let mut state = ctx.0.state.borrow_mut();
        state
            .tab_by_id(id)
            .is_some_and(|tab| apply_aborted_load(tab, request))
    };
    if cleared {
        if ctx.is_active_tab(id) {
            Rows(ctx).sync_address();
        }
        ctx.changed();
    }
    cleared
}

fn picker_disallowed_notice_key(ctx: &Context, location: &Location) -> Option<&'static str> {
    let in_picker = ctx.read_untracked(|state| state.picker.is_some());
    if !in_picker || LocationCapabilities::for_location(location).allowed_in_picker {
        return None;
    }
    Some(if matches!(location, Location::Archive(_)) {
        "archive-picker-local"
    } else {
        "remote-picker-local"
    })
}

pub(super) fn reject_picker_navigation(
    ctx: &Context,
    location: &Location,
    sync_tab_id: Option<u64>,
) -> bool {
    let Some(notice_key) = picker_disallowed_notice_key(ctx, location) else {
        return false;
    };
    ctx.report_notice(i18n::text_untracked(notice_key));
    if let Some(id) = sync_tab_id
        && ctx.is_active_tab(id)
    {
        Rows(ctx).sync_address();
    }
    true
}

pub(super) fn reject_picker_load(
    ctx: &Context,
    id: u64,
    request: &LoadRequest,
    location: &Location,
) -> bool {
    let Some(notice_key) = picker_disallowed_notice_key(ctx, location) else {
        return false;
    };
    if clear_aborted_load(ctx, id, request) {
        ctx.report_notice(i18n::text_untracked(notice_key));
    }
    true
}

pub(super) fn finish_tab_contents_load(
    ctx: &Context,
    id: u64,
    request: &LoadRequest,
    location: Location,
    contents: Contents,
) -> bool {
    let mut need_save = false;
    let applied = {
        let mut state = ctx.0.state.borrow_mut();
        let Some(tab) = state.tab_by_id(id) else {
            return false;
        };
        let prior_pin = tab.pinned.then(|| tab.navigation.location().clone());
        match tab.navigation.finish_load(request, Ok(None)) {
            Ok(LoadOutcome::Applied) => {
                tab.clear_load_work(request.id());
                tab.enrichment = None;
                tab.contents = contents;
                if request.records_recent() {
                    state.places.record(location.clone());
                    need_save = true;
                }
                if let Some(old_loc) = prior_pin
                    && sync_pinned_navigation(&mut state, &old_loc, &location)
                {
                    need_save = true;
                }
                true
            }
            Ok(LoadOutcome::Stale) | Err(_) => false,
        }
    };
    if !applied {
        return false;
    }
    if need_save {
        ctx.save_places();
    }
    let rows = Rows(ctx);
    rows.apply_location_view_settings(id, &location);
    rows.reproject(id);
    rows.restore_active_scroll_if(id);
    true
}

pub(super) fn validate_directories_and_apply(
    ctx: &Context,
    task_name: &'static str,
    paths: Vec<PathBuf>,
    apply: impl FnOnce(&Context, Vec<PathBuf>) -> bool + 'static,
    on_done: impl FnOnce(bool) + 'static,
) {
    if paths.is_empty() {
        on_done(false);
        return;
    }
    let weak = ctx.downgrade();
    let task = ctx
        .services()
        .tasks
        .spawn_blocking_named(task_name, move || {
            let all_dirs = paths.iter().all(|path| path.is_dir());
            (paths, all_dirs)
        });
    ctx.services().owner.with(|| {
        drop(spawn_local(async move {
            let Ok((paths, true)) = task.await else {
                on_done(false);
                return;
            };
            let Some(ctx) = weak.upgrade() else {
                on_done(false);
                return;
            };
            on_done(apply(&ctx, paths));
        }));
    });
}

pub(super) enum DirLoadMsg {
    Partial(Arc<directory::DirectorySnapshot>),
    Done(Result<Option<Arc<directory::DirectorySnapshot>>, directory::Error>),
}

/// Drain immediately queued cumulative partial snapshots so only the newest partial is
/// projected, promoting an already-queued terminal [`DirLoadMsg::Done`] without dropping it.
pub(super) fn coalesce_dir_load_msg(
    first: DirLoadMsg,
    rx: &mut mpsc::UnboundedReceiver<DirLoadMsg>,
) -> DirLoadMsg {
    let DirLoadMsg::Partial(mut latest) = first else {
        return first;
    };
    while let Ok(next) = rx.try_recv() {
        match next {
            DirLoadMsg::Partial(newer) => latest = newer,
            done @ DirLoadMsg::Done(_) => return done,
        }
    }
    DirLoadMsg::Partial(latest)
}

impl Navigator<'_> {
    fn inspect_places_metadata(&self, id: u64, locations: &[Location]) {
        let rows = Rows(self.0);
        let local_paths: Vec<PathBuf> = locations
            .iter()
            .filter_map(|loc| rows.resolve_path_untracked(loc))
            .collect();
        if local_paths.is_empty() {
            rows::clear_place_entries(self.0, id);
            return;
        }
        let work = self
            .0
            .services()
            .tasks
            .named_child("Inspect place metadata");
        let scope = (*work).clone();
        let cancel = work.token();
        let generation = {
            let mut state = self.0.0.state.borrow_mut();
            let Some(tab) = state.tab_by_id(id) else {
                return;
            };
            tab.set_place_inspection(work)
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mime = directory::MimeGeneration::current();
        drop(
            scope.spawn_blocking_named("Inspect place entries", move || {
                let mut map = HashMap::with_capacity(local_paths.len());
                for path in local_paths {
                    if cancel.is_cancelled() {
                        return;
                    }
                    if let Ok(entry) = directory::Entry::inspect_in(&mime, &path) {
                        map.insert(path, entry);
                    }
                }
                let _ = tx.send(map);
            }),
        );
        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let Some(entries) = rx.recv().await else {
                    if let Some(ctx) = weak.upgrade() {
                        let mut state = ctx.0.state.borrow_mut();
                        if let Some(tab) = state.tab_by_id(id) {
                            tab.clear_place_inspection(generation);
                        }
                    }
                    return;
                };
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                let still_current = ctx.read_untracked(|state| {
                    state.tabs.by_id(id).is_some_and(|tab| {
                        tab.is_place_inspection_current(generation)
                            && matches!(tab.contents, Contents::Places(_))
                    })
                });
                if !still_current {
                    return;
                }
                rows::set_place_entries(&ctx, id, entries);
                ctx.update(|state| {
                    if let Some(tab) = state.tab_by_id(id) {
                        tab.clear_place_inspection(generation);
                    }
                });
            }));
        });
    }

    pub(super) fn spawn_tab_load<T: Send + 'static>(
        &self,
        id: u64,
        request: LoadRequest,
        work_name: &'static str,
        sync_address: bool,
        spawn_worker: impl FnOnce(Scope, CancellationToken, mpsc::UnboundedSender<T>),
        on_result: impl FnOnce(&Context, u64, &LoadRequest, T) + 'static,
    ) {
        let (scope, cancel, is_active) = {
            let mut state = self.0.0.state.borrow_mut();
            let is_active = state.tab().id == id;
            let Some(tab) = state.tab_by_id(id) else {
                return;
            };
            if !tab.navigation.is_current_request(&request) {
                return;
            }
            let work = self.0.services().tasks.named_child(work_name);
            let scope = (*work).clone();
            let cancel = work.token();
            tab.set_load_work(request.id(), work);
            (scope, cancel, is_active)
        };
        if sync_address && is_active {
            Rows(self.0).sync_address();
        }
        self.0.changed();
        let (tx, mut rx) = mpsc::unbounded_channel();
        spawn_worker(scope, cancel, tx);
        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let Some(result) = rx.recv().await else {
                    if let Some(ctx) = weak.upgrade() {
                        let _ = clear_aborted_load(&ctx, id, &request);
                    }
                    return;
                };
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                on_result(&ctx, id, &request, result);
            }));
        });
    }

    pub(super) fn start_load(&self, id: u64, request: LoadRequest) {
        self.clear_watch(id);
        let location = request.location().clone();
        if request.path().is_some() {
            self.start_directory_load(id, request);
            return;
        }
        match location {
            Location::Recent => {
                const RECENT_DISPLAY_LIMIT: usize = 200;
                let mime = directory::MimeGeneration::current();
                self.spawn_tab_load(
                    id,
                    request,
                    "Load recent files",
                    false,
                    move |scope, cancel, tx| {
                        drop(
                            scope.spawn_blocking_named("Read recently-used.xbel", move || {
                                let outcome = gds::service::desktop::recent_files::list_default()
                                    .map_err(|err| err.to_string())
                                    .map(|items| {
                                        let mut entries = Vec::with_capacity(
                                            items.len().min(RECENT_DISPLAY_LIMIT),
                                        );
                                        for item in items {
                                            if cancel.is_cancelled()
                                                || entries.len() >= RECENT_DISPLAY_LIMIT
                                            {
                                                break;
                                            }
                                            if let Ok(entry) =
                                                directory::Entry::inspect_in(&mime, &item.path)
                                            {
                                                entries.push(entry);
                                            }
                                        }
                                        entries
                                    });
                                let _ = tx.send(outcome);
                            }),
                        );
                    },
                    |ctx, id, request, result| {
                        let loaded = match result {
                            Ok(entries) => Loaded::Recent(entries),
                            Err(error) => Loaded::Unavailable(error),
                        };
                        if Rows(ctx).finish_collection_load(id, request, loaded) {
                            Navigator(ctx).start_recent_watch(id);
                        }
                    },
                );
            }
            Location::Favorites => {
                let places = self
                    .0
                    .read_untracked(|state| state.places.favorites.clone());
                if Rows(self.0).finish_collection_load(id, &request, Loaded::Places(places.clone()))
                {
                    self.inspect_places_metadata(id, &places);
                }
            }
            Location::Volumes => {
                self.0.services().volumes.refresh();
                let _ = Rows(self.0).finish_collection_load(id, &request, Loaded::Volumes);
            }
            Location::Network => {
                self.spawn_tab_load(
                    id,
                    request,
                    "Load network mounts",
                    true,
                    |scope, _cancel, tx| {
                        drop(scope.spawn_blocking_named("Read network mounts", move || {
                            let _ = tx.send(volumes::read_network_mounts());
                        }));
                    },
                    |ctx, id, request, result| {
                        let loaded = Loaded::Network(result.map_err(|error| error.to_string()));
                        let _ = Rows(ctx).finish_collection_load(id, request, loaded);
                    },
                );
            }
            Location::Trash => {
                self.spawn_tab_load(
                    id,
                    request,
                    "Load Trash",
                    false,
                    |scope, _cancel, tx| {
                        drop(scope.spawn_blocking_named("List Trash", move || {
                            let _ = tx.send(recycle::list());
                        }));
                    },
                    |ctx, id, request, result| {
                        let loaded = match result {
                            Ok(entries) => Loaded::Trash(entries),
                            Err(error) => Loaded::Unavailable(error.to_string()),
                        };
                        if Rows(ctx).finish_collection_load(id, request, loaded) {
                            Navigator(ctx).start_trash_watch(id);
                        }
                    },
                );
            }
            Location::Tags(tag_addr) => {
                let tag_prefs = self.0.services().preferences.snapshot().tags;
                if !tag_prefs.enabled {
                    let _ = Rows(self.0).finish_collection_load(
                        id,
                        &request,
                        Loaded::Unavailable(i18n::text_untracked("tags-unavailable")),
                    );
                    return;
                }
                let tag = tag_addr.tag().to_owned();
                let commands = tag_prefs.commands;
                let mime = directory::MimeGeneration::current();
                self.spawn_tab_load(
                    id,
                    request,
                    "Load tags",
                    false,
                    move |scope, cancel, tx| {
                        let blocking_scope = scope.clone();
                        drop(scope.spawn_named("Browse tags", async move {
                            let outcome = async {
                                let backend =
                                    tags::connect(&commands).await.map_err(|e| e.to_string())?;
                                let listing =
                                    backend.browse(&tag).await.map_err(|e| e.to_string())?;
                                let files = listing.files.clone();
                                let entries = blocking_scope
                                    .spawn_blocking_named("Inspect tagged files", move || {
                                        let mut entries = Vec::with_capacity(files.len());
                                        for path in files {
                                            if cancel.is_cancelled() {
                                                break;
                                            }
                                            if let Ok(entry) =
                                                directory::Entry::inspect_in(&mime, &path)
                                            {
                                                entries.push(entry);
                                            }
                                        }
                                        entries
                                    })
                                    .await
                                    .unwrap_or_default();
                                Ok::<_, String>((listing, backend, entries))
                            }
                            .await;
                            let _ = tx.send(outcome);
                        }));
                    },
                    |ctx, id, request, result| {
                        let loaded = match result {
                            Ok((listing, backend, entries)) => Loaded::Tags {
                                listing,
                                backend,
                                entries,
                            },
                            Err(error) => Loaded::Unavailable(error),
                        };
                        let _ = Rows(ctx).finish_collection_load(id, request, loaded);
                    },
                );
            }
            Location::Directory(_) | Location::Volume { .. } => {
                let _ = Rows(self.0).finish_collection_load(
                    id,
                    &request,
                    Loaded::Unavailable(i18n::text_untracked("device-not-mounted")),
                );
            }
            Location::Remote(address) => {
                RemoteLoader(self.0).load_remote(id, request, address, fallback_network);
            }
            Location::Archive(address) => {
                ArchiveLoader(self.0).load_archive(id, request, address);
            }
        }
    }

    fn start_directory_load(&self, id: u64, request: LoadRequest) {
        let stream_options = self
            .0
            .services()
            .preferences
            .snapshot()
            .files
            .streaming
            .options();
        let (scope, cancel) = {
            let mut state = self.0.0.state.borrow_mut();
            let Some(tab) = state.tab_by_id(id) else {
                return;
            };
            if !tab.navigation.is_current_request(&request) {
                return;
            }
            let work = self.0.services().tasks.named_child("Load directory");
            let scope = (*work).clone();
            let cancel = work.token();
            tab.set_load_work(request.id(), work);
            (scope, cancel)
        };
        self.0.changed();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let req = request.clone();
        let mime = directory::MimeGeneration::current();
        drop(scope.spawn_blocking_named("Read directory", move || {
            let progress_tx = tx.clone();
            let result = req.load_base_streaming(&mime, stream_options, &cancel, move |snapshot| {
                let _ = progress_tx.send(DirLoadMsg::Partial(snapshot));
            });
            let _ = tx.send(DirLoadMsg::Done(result));
        }));

        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let mut done_received = false;
                while let Some(raw_msg) = rx.recv().await {
                    let msg = coalesce_dir_load_msg(raw_msg, &mut rx);
                    let Some(ctx) = weak.upgrade() else {
                        break;
                    };
                    match msg {
                        DirLoadMsg::Partial(snapshot) => {
                            let mut pin_saved = false;
                            let outcome = {
                                let mut state = ctx.0.state.borrow_mut();
                                let Some(tab) = state.tab_by_id(id) else {
                                    break;
                                };
                                let prior_pin =
                                    tab.pinned.then(|| tab.navigation.location().clone());
                                let outcome = tab.navigation.apply_partial_load(&request, snapshot);
                                if outcome != PartialLoadOutcome::Stale {
                                    tab.contents = Contents::Directory;
                                }
                                if outcome == PartialLoadOutcome::FirstCommit
                                    && let Some(old_loc) = prior_pin
                                {
                                    let new_loc = tab.navigation.location().clone();
                                    pin_saved =
                                        sync_pinned_navigation(&mut state, &old_loc, &new_loc);
                                }
                                outcome
                            };
                            if pin_saved {
                                ctx.save_places();
                            }
                            let rows = Rows(&ctx);
                            match outcome {
                                PartialLoadOutcome::FirstCommit => {
                                    rows::invalidate_sort_cache(&ctx, id);
                                    rows.apply_location_view_settings(id, request.location());
                                    rows.reproject(id);
                                }
                                PartialLoadOutcome::Updated => {
                                    rows::invalidate_sort_cache(&ctx, id);
                                    rows.reproject(id);
                                }
                                PartialLoadOutcome::Stale => break,
                            }
                        }
                        DirLoadMsg::Done(result) => {
                            done_received = true;
                            let mut need_save = false;
                            let finished = {
                                let mut state = ctx.0.state.borrow_mut();
                                let Some(tab) = state.tab_by_id(id) else {
                                    break;
                                };
                                let prior_pin =
                                    tab.pinned.then(|| tab.navigation.location().clone());
                                let finish = tab.navigation.finish_load(&request, result);
                                match finish {
                                    Ok(LoadOutcome::Stale) => None,
                                    Ok(LoadOutcome::Applied) => {
                                        for warning in tab.navigation.directory_warnings() {
                                            tracing::warn!(
                                                path = %warning.path.display(),
                                                operation = ?warning.operation,
                                                error = %warning.source,
                                                "directory scan entry warning"
                                            );
                                        }
                                        tab.clear_load_work(request.id());
                                        tab.contents = Contents::Directory;
                                        let loc = tab.navigation.location().clone();
                                        if request.records_recent() {
                                            state.places.record(loc.clone());
                                            need_save = true;
                                        }
                                        if let Some(old_loc) = prior_pin
                                            && sync_pinned_navigation(&mut state, &old_loc, &loc)
                                        {
                                            need_save = true;
                                        }
                                        Some(Ok(loc))
                                    }
                                    Err(error) => {
                                        tab.clear_load_work(request.id());
                                        if error.is_cancelled() {
                                            None
                                        } else {
                                            tab.contents = Contents::Unavailable(error.to_string());
                                            tab.rows.clear();
                                            tab.backing =
                                                SelectionBacking::from_items(std::iter::empty());
                                            Some(Err(()))
                                        }
                                    }
                                }
                            };
                            let rows = Rows(&ctx);
                            match finished {
                                None => {}
                                Some(Ok(loc)) => {
                                    if need_save {
                                        ctx.save_places();
                                    }
                                    rows::invalidate_sort_cache(&ctx, id);
                                    rows.apply_location_view_settings(id, &loc);
                                    rows.reproject(id);
                                    Navigator(&ctx).start_watch(id);
                                    EnrichmentRunner(&ctx).enrich_directory(id);
                                    rows.restore_active_scroll_if(id);
                                }
                                Some(Err(())) => {
                                    rows::invalidate_sort_cache(&ctx, id);
                                    rows.apply_location_view_settings(id, request.location());
                                    ctx.changed();
                                    if ctx.is_active_tab(id) {
                                        ctx.update_selection(|_| {});
                                    }
                                }
                            }
                            break;
                        }
                    }
                }
                if !done_received && let Some(ctx) = weak.upgrade() {
                    let _ = clear_aborted_load(&ctx, id, &request);
                }
            }));
        });
    }
}
