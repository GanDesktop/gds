//! Tab navigation, history traversal, filter/view controls, favorites, and tab lifecycle.

use std::path::{Path, PathBuf};

use gds::ui::IconName;
use zgui::prelude::*;
use zgui::reactive::spawn_local;

use super::super::{
    projection::{
        capabilities::LocationCapabilities,
        rows::{Rows, pinned_tab_locations, sync_pinned_navigation},
    },
    state::{
        context::Context,
        model::{
            AddressPresentation, ConfirmOptions, Contents, InitialVisit, Row, RowKey, State, Tab,
            remote_task_key,
        },
    },
};
use super::{
    archive::{ArchiveLoader, archive_fallback_location},
    enrichment::EnrichmentRunner,
    remote::RemoteLoader,
};
use crate::{
    entities::{
        file::{ViewMode, directory},
        location::{
            Location,
            navigation::{self, LoadRequest},
            scheme,
        },
    },
    features::connect_server::Intent,
    shared::{i18n, lib::selection::SelectionBacking},
};

fn reads_file_metadata(location: &Location, path: Option<&Path>) -> bool {
    path.is_some()
        || matches!(
            location,
            Location::Favorites | Location::Recent | Location::Tags(_)
        )
}

pub(super) fn fallback_network(ctx: &Context, id: u64) {
    Navigator(ctx).open_in_tab(id, Location::Network);
}

enum TabTransition {
    Open(Location),
    Refresh(Location),
    History { index: usize, location: Location },
}

impl TabTransition {
    fn location(&self) -> &Location {
        match self {
            Self::Open(loc) | Self::Refresh(loc) | Self::History { location: loc, .. } => loc,
        }
    }

    fn is_refresh(&self) -> bool {
        matches!(self, Self::Refresh(_))
    }

    fn sync_address_on_reject(&self) -> bool {
        matches!(self, Self::Open(_))
    }
}

pub(in crate::pages::workspace) struct Navigator<'a>(pub &'a Context);

impl Navigator<'_> {
    pub(in crate::pages::workspace) fn open(&self, location: Location) {
        let id = self.0.read_untracked(|state| state.tab().id);
        self.open_in_tab(id, location);
    }

    pub(in crate::pages::workspace) fn open_in_tab(&self, id: u64, location: Location) {
        self.dispatch_tab_transition(id, TabTransition::Open(location));
    }

    fn dispatch_tab_transition(&self, id: u64, transition: TabTransition) {
        let rows = Rows(self.0);
        let location = transition.location().clone();
        let in_picker = self.0.read_untracked(|state| state.picker.is_some());
        if in_picker && !LocationCapabilities::for_location(&location).allowed_in_picker {
            let notice_key = if matches!(location, Location::Archive(_)) {
                "archive-picker-local"
            } else {
                "remote-picker-local"
            };
            self.0.report_notice(i18n::text_untracked(notice_key));
            if transition.sync_address_on_reject() && self.0.is_active_tab(id) {
                rows.sync_address();
            }
            return;
        }
        if self
            .0
            .is_background_task_busy_untracked(&remote_task_key(id))
            && self.0.read_untracked(|state| {
                state
                    .tabs
                    .by_id(id)
                    .is_some_and(|tab| matches!(tab.contents, Contents::Remote { .. }))
            })
        {
            self.0
                .report_notice(i18n::text_untracked("remote-task-running"));
            if transition.sync_address_on_reject() && self.0.is_active_tab(id) {
                rows.sync_address();
            }
            return;
        }

        rows.save_active_scroll_if(id);
        if !transition.is_refresh() && self.0.is_active_tab(id) {
            self.0.reset_typeahead();
            self.0
                .chrome()
                .address_presentation
                .set(AddressPresentation::Breadcrumbs);
        }
        let resolved = rows.resolve_path_untracked(&location);
        if transition.is_refresh() {
            if let Location::Archive(address) = &location {
                self.0
                    .services()
                    .archives
                    .invalidate(address.archive_path());
            }
            let cache = self.0.inspections().cache();
            if let Some(dir) = resolved.as_deref() {
                cache.retry_failed_in(dir);
            } else {
                cache.retry_failed();
            }
        }
        let pref_show_hidden = self.0.services().preferences.snapshot().files.show_hidden;
        let unavailable_volume = matches!(location, Location::Volume { .. }) && resolved.is_none();
        enum Dispatch {
            Remote(LoadRequest, gds::service::remote::Address),
            Archive(LoadRequest, gds::service::archive::ArchiveAddress),
            Standard(LoadRequest),
            UnavailableVolume {
                is_active: bool,
                pin_saved: bool,
                apply_view_settings: bool,
            },
        }
        let (had_connect_prompt, dispatch) = {
            let mut state = self.0.0.state.borrow_mut();
            let is_active = state.tab().id == id;
            let Some(tab) = state.tab_by_id(id) else {
                return;
            };
            let prior_pin =
                (!transition.is_refresh() && tab.pinned).then(|| tab.navigation.location().clone());
            let options = directory::ReadOptions {
                show_hidden: if transition.is_refresh() {
                    pref_show_hidden || tab.reveal_hidden
                } else {
                    pref_show_hidden
                },
            };
            let request_opt = match &transition {
                TabTransition::Open(loc) => Some(tab.navigation.prepare_open(
                    loc.clone(),
                    if unavailable_volume { None } else { resolved },
                    options,
                )),
                TabTransition::Refresh(_) => {
                    if unavailable_volume {
                        Some(tab.navigation.prepare_refresh(None, options))
                    } else if matches!(tab.initial, InitialVisit::Explicit) {
                        tab.initial = InitialVisit::Restored;
                        Some(tab.navigation.prepare_initial(resolved, options, true))
                    } else {
                        Some(tab.navigation.prepare_refresh(resolved, options))
                    }
                }
                TabTransition::History { index, .. } => tab.navigation.prepare_history(
                    *index,
                    if unavailable_volume { None } else { resolved },
                    options,
                ),
            };
            let Some(request) = request_opt else {
                return;
            };
            let had_connect_prompt = tab.awaiting_connect_request().is_some();
            tab.cancel_work();
            tab.enrichment = None;
            if !transition.is_refresh() {
                tab.search = None;
                tab.reveal.clear();
                tab.reveal_hidden = false;
            }
            if unavailable_volume {
                if !transition.is_refresh() {
                    tab.initial = InitialVisit::Explicit;
                }
                let _ = tab.navigation.finish_load(&request, Ok(None));
                tab.contents = Contents::Unavailable(i18n::text_untracked("device-not-mounted"));
                tab.sort_cache = None;
                tab.rows.clear();
                tab.backing = SelectionBacking::from_items(std::iter::empty());
                let pin_saved = prior_pin
                    .is_some_and(|old_loc| sync_pinned_navigation(&mut state, &old_loc, &location));
                (
                    had_connect_prompt,
                    Dispatch::UnavailableVolume {
                        is_active,
                        pin_saved,
                        apply_view_settings: !transition.is_refresh(),
                    },
                )
            } else {
                if matches!(transition, TabTransition::Open(_)) {
                    tab.initial = InitialVisit::Restored;
                }
                let dispatch = match scheme::browse(&location) {
                    scheme::Browse::Remote(address) => Dispatch::Remote(request, address.clone()),
                    scheme::Browse::Archive(address) => Dispatch::Archive(request, address.clone()),
                    scheme::Browse::Location | scheme::Browse::Tags => Dispatch::Standard(request),
                };
                (had_connect_prompt, dispatch)
            }
        };
        self.cancel_open_connector_if_owned(had_connect_prompt);
        match dispatch {
            Dispatch::UnavailableVolume {
                is_active,
                pin_saved,
                apply_view_settings,
            } => {
                if pin_saved {
                    self.0.save_places();
                }
                self.clear_watch(id);
                if apply_view_settings {
                    rows.apply_location_view_settings(id, &location);
                    if is_active {
                        self.0.update_selection(|_| {});
                    }
                }
                self.0.changed();
            }
            Dispatch::Remote(request, address) => {
                if !transition.is_refresh() && self.0.is_active_tab(id) {
                    self.0.inputs().recursive_search.set(false);
                }
                self.clear_watch(id);
                RemoteLoader(self.0).load_remote(id, request, address, fallback_network);
            }
            Dispatch::Archive(request, address) => {
                if !transition.is_refresh() && self.0.is_active_tab(id) {
                    self.0.inputs().recursive_search.set(false);
                }
                self.clear_watch(id);
                ArchiveLoader(self.0).load_archive(id, request, address);
            }
            Dispatch::Standard(request) => {
                if !transition.is_refresh() && self.0.is_active_tab(id) {
                    self.0.inputs().recursive_search.set(false);
                }
                self.start_load(id, request);
                if transition.is_refresh() {
                    let rerun = self.0.update(|state| {
                        let Some(tab) = state.tab_by_id(id) else {
                            return false;
                        };
                        if tab.is_search_tree_active() {
                            true
                        } else {
                            if tab.search.as_ref().is_some_and(|s| !s.is_active()) {
                                tab.search = None;
                            }
                            false
                        }
                    });
                    if rerun {
                        self.schedule_recursive_search(id, false);
                    }
                }
            }
        }
    }

    pub(in crate::pages::workspace) fn open_address(&self) {
        let raw = self.0.inputs().address.get_untracked();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            Rows(self.0).sync_address();
            return;
        }
        let target = if scheme::recognizes(trimmed) {
            scheme::parse(trimmed).map_err(|error| error.to_string())
        } else {
            let (current_dir, home) = self.0.read_untracked(|state| {
                let dir = state
                    .tab()
                    .navigation
                    .path()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| state.home.clone());
                (dir, state.home.clone())
            });
            navigation::resolve_input(trimmed, &current_dir, Some(&home))
                .map(|path| Location::from(path.as_path()))
                .map_err(|error| error.to_string())
        };
        match target {
            Ok(location) => {
                self.0
                    .chrome()
                    .address_presentation
                    .set(AddressPresentation::Breadcrumbs);
                self.open(location);
                self.0.focus_content();
            }
            Err(error) => {
                self.0.report_notice(error);
            }
        }
    }

    pub(in crate::pages::workspace) fn refresh_mime_and_files(&self) {
        let refresh_separately = self.0.read_untracked(|state| {
            let nav = &state.tab().navigation;
            !nav.is_loading() && !reads_file_metadata(nav.location(), nav.path())
        });
        if refresh_separately {
            self.refresh();
        }
        if let Some(gds) = gds::app::Gds::try_current() {
            directory::MimeCatalog::reload(&gds);
        }
    }

    pub(in crate::pages::workspace) fn refresh_after_mime_reload(&self) {
        let tabs = self.0.read_untracked(|state| {
            state
                .tabs
                .iter()
                .map(|tab| {
                    let nav = &tab.navigation;
                    let pending = nav.pending_location().is_some();
                    let reads = if let Some(location) = nav.pending_location() {
                        reads_file_metadata(location, nav.pending_path())
                    } else {
                        reads_file_metadata(nav.location(), nav.path())
                    };
                    (tab.id, pending, reads)
                })
                .collect::<Vec<_>>()
        });
        for (id, pending, reads) in tabs {
            if !reads {
                Rows(self.0).reproject(id);
            } else if pending {
                let request = self
                    .0
                    .0
                    .state
                    .borrow_mut()
                    .tab_by_id(id)
                    .and_then(|tab| tab.navigation.restart_pending_read());
                if let Some(request) = request {
                    self.start_load(id, request);
                }
            } else {
                self.refresh_tab(id);
            }
        }
    }

    pub(in crate::pages::workspace) fn refresh(&self) {
        let id = self.0.read_untracked(|state| state.tab().id);
        self.refresh_tab(id);
    }

    pub(in crate::pages::workspace) fn reveal_paths(&self, paths: Vec<PathBuf>) {
        let reproject_ids = self.0.update(|state| {
            if paths.is_empty() {
                state.tab_mut().reveal.clear();
                return Vec::new();
            }
            let mut reproject_ids = Vec::new();
            for tab in &mut state.tabs {
                let tab_dir = tab
                    .navigation
                    .pending_path()
                    .or_else(|| tab.navigation.path());
                let matching: Vec<PathBuf> = paths
                    .iter()
                    .filter(|path| path.parent().is_some() && path.parent() == tab_dir)
                    .cloned()
                    .collect();
                if matching.is_empty() {
                    continue;
                }
                let all_present = !tab.navigation.is_loading()
                    && matching.iter().all(|target| {
                        tab.rows
                            .iter()
                            .any(|row| row.live_local_path() == Some(target.as_path()))
                    });
                tab.reveal = matching;
                if all_present {
                    reproject_ids.push(tab.id);
                }
            }
            reproject_ids
        });
        let rows = Rows(self.0);
        for id in reproject_ids {
            rows.reproject(id);
        }
    }

    pub(in crate::pages::workspace) fn refresh_tab(&self, id: u64) {
        let Some(location) = self.0.read_untracked(|state| {
            state
                .tabs
                .by_id(id)
                .map(|tab| tab.navigation.location().clone())
        }) else {
            return;
        };
        self.dispatch_tab_transition(id, TabTransition::Refresh(location));
    }

    pub(in crate::pages::workspace) fn refresh_tag_tabs(&self) {
        let ids: Vec<u64> = self.0.read_untracked(|state| {
            state
                .tabs
                .iter()
                .filter(|tab| matches!(tab.navigation.location(), Location::Tags(_)))
                .map(|tab| tab.id)
                .collect()
        });
        for id in ids {
            self.refresh_tab(id);
        }
    }

    pub(in crate::pages::workspace) fn refresh_location(&self, location: &Location) {
        let ids: Vec<u64> = self.0.read_untracked(|state| {
            state
                .tabs
                .iter()
                .filter(|tab| tab.navigation.location() == location)
                .map(|tab| tab.id)
                .collect()
        });
        for id in ids {
            self.refresh_tab(id);
        }
    }

    pub(in crate::pages::workspace) fn history(&self, forward: bool) {
        let target = self.0.read_untracked(|state| {
            let tab = state.tab();
            let (target_index, location) = if forward {
                tab.navigation.forward_target()
            } else {
                tab.navigation.back_target()
            }?;
            Some((tab.id, target_index, location.clone()))
        });
        if let Some((id, index, location)) = target {
            self.visit_history(id, index, &location);
        }
    }

    pub(in crate::pages::workspace) fn visit_history(
        &self,
        id: u64,
        index: usize,
        location: &Location,
    ) {
        self.dispatch_tab_transition(
            id,
            TabTransition::History {
                index,
                location: location.clone(),
            },
        );
    }

    pub(in crate::pages::workspace) fn cancel_location_load(&self) {
        let (tab_id, had_connect_prompt, unopened_remote, unopened_archive) =
            self.0.update(|state| {
                let tab = state.tab_mut();
                let had_connect_prompt = tab.awaiting_connect_request().is_some();
                tab.navigation.cancel_pending();
                tab.cancel_work();
                let unopened_remote = matches!(tab.navigation.location(), Location::Remote(_))
                    && !matches!(tab.contents, Contents::Remote { .. });
                let unopened_archive = match tab.navigation.location() {
                    Location::Archive(address)
                        if !matches!(tab.contents, Contents::Archive { .. }) =>
                    {
                        archive_fallback_location(address)
                    }
                    _ => None,
                };
                (
                    tab.id,
                    had_connect_prompt,
                    unopened_remote,
                    unopened_archive,
                )
            });
        self.cancel_open_connector_if_owned(had_connect_prompt);
        if unopened_remote {
            self.open_in_tab(tab_id, Location::Network);
        } else if let Some(parent) = unopened_archive {
            self.open_in_tab(tab_id, parent);
        } else {
            Rows(self.0).sync_address();
        }
    }

    fn cancel_open_connector_if_owned(&self, owned: bool) {
        if owned
            && self
                .0
                .services()
                .connector
                .pending_untracked()
                .is_some_and(|(_, intent)| intent == Intent::Open)
        {
            self.0.services().connector.cancel();
        }
    }

    pub(in crate::pages::workspace) fn parent(&self) {
        let parent = self
            .0
            .read_untracked(|state| scheme::parent(state.tab().navigation.location()));
        if let Some(location) = parent {
            self.open(location);
        }
    }

    pub(in crate::pages::workspace) fn new_tab(&self, location: Option<Location>) {
        let in_picker = self.0.read_untracked(|state| state.picker.is_some());
        if in_picker
            && let Some(loc) = location.as_ref()
            && !LocationCapabilities::for_location(loc).allowed_in_picker
        {
            let notice_key = if matches!(loc, Location::Archive(_)) {
                "archive-picker-local"
            } else {
                "remote-picker-local"
            };
            self.0.report_notice(i18n::text_untracked(notice_key));
            return;
        }
        let rows = Rows(self.0);
        rows.save_active_scroll();
        let new_id = {
            let mut state = self.0.0.state.borrow_mut();
            let target = location.unwrap_or_else(|| Location::from(state.home.as_path()));
            let id = state.next_tab;
            state.next_tab += 1;
            let insert_at = (state.active_index() + 1).min(state.tabs.len());
            let pinned_end = state
                .tabs
                .iter()
                .position(|tab| !tab.pinned)
                .unwrap_or(state.tabs.len());
            let index = insert_at.max(pinned_end);
            let tab = Tab::new(id, target, &state.places, false);
            state.tabs.insert_and_activate(index, tab);
            id
        };
        rows.sync_active_chrome();
        self.0.changed();
        self.refresh_tab(new_id);
        self.0.focus_content();
    }

    pub(in crate::pages::workspace) fn open_new_tabs_at_directories(
        &self,
        paths: Vec<PathBuf>,
        index: usize,
    ) -> bool {
        if paths.is_empty() {
            return false;
        }
        let mut unique = Vec::with_capacity(paths.len());
        for path in paths {
            if !unique.contains(&path) {
                unique.push(path);
            }
        }
        if unique.is_empty() {
            return false;
        }
        let rows = Rows(self.0);
        rows.save_active_scroll();
        let new_ids = {
            let mut state = self.0.0.state.borrow_mut();
            let pinned_end = state
                .tabs
                .iter()
                .position(|tab| !tab.pinned)
                .unwrap_or(state.tabs.len());
            let insert_at = index.clamp(pinned_end, state.tabs.len());
            let mut ids = Vec::with_capacity(unique.len());
            let mut new_tabs = Vec::with_capacity(unique.len());
            for path in unique {
                let id = state.next_tab;
                state.next_tab += 1;
                let tab = Tab::new(id, Location::from(path.as_path()), &state.places, false);
                new_tabs.push(tab);
                ids.push(id);
            }
            state
                .tabs
                .insert_batch_and_activate_last(insert_at, new_tabs);
            ids
        };
        rows.sync_active_chrome();
        self.0.changed();
        for id in new_ids {
            self.refresh_tab(id);
        }
        self.0.focus_content();
        true
    }

    pub(in crate::pages::workspace) fn open_new_tabs_at(
        &self,
        paths: Vec<PathBuf>,
        index: usize,
        on_done: impl FnOnce(bool) + 'static,
    ) {
        if paths.is_empty() {
            on_done(false);
            return;
        }
        let weak = self.0.downgrade();
        let task = self.0.services().tasks.spawn_blocking_named(
            "Validate folders for new tabs",
            move || {
                let all_dirs = paths.iter().all(|path| path.is_dir());
                (paths, all_dirs)
            },
        );
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let Ok((paths, true)) = task.await else {
                    on_done(false);
                    return;
                };
                let Some(ctx) = weak.upgrade() else {
                    on_done(false);
                    return;
                };
                let succeeded = Navigator(&ctx).open_new_tabs_at_directories(paths, index);
                on_done(succeeded);
            }));
        });
    }

    pub(in crate::pages::workspace) fn select_tab(&self, index: usize) {
        let rows = Rows(self.0);
        rows.save_active_scroll();
        let (changed, needs_hidden_refresh) = {
            let mut state = self.0.0.state.borrow_mut();
            if state.tabs.select(index) {
                let tab = state.tab();
                let pref_hidden = self.0.services().preferences.snapshot().files.show_hidden;
                let mismatch = tab
                    .navigation
                    .directory_hidden_mismatch(pref_hidden || tab.reveal_hidden);
                (true, mismatch.then_some(tab.id))
            } else {
                (false, None)
            }
        };
        if changed {
            self.0.changed();
            self.0
                .chrome()
                .address_presentation
                .set(AddressPresentation::Breadcrumbs);
            rows.sync_active_chrome();
            self.0.update_selection(|_| {});
            rows.restore_active_scroll();
            if let Some(id) = needs_hidden_refresh {
                self.refresh_tab(id);
            }
        }
    }

    pub(in crate::pages::workspace) fn tab_index(&self, id: u64) -> Option<usize> {
        self.0.read_untracked(|state| state.tabs.position_by_id(id))
    }

    pub(in crate::pages::workspace) fn close_tab(&self, index: usize) {
        let rows = Rows(self.0);
        let target = self.0.read_untracked(|state| {
            let tab = state.tabs.get(index)?;
            let loc = tab.navigation.location();
            let title = match loc {
                Location::Volume { identity, relative } if relative.is_empty() => rows
                    .volume_at_location_untracked(identity)
                    .map_or_else(|| loc.label(), |v| v.name),
                _ => loc.label(),
            };
            Some((tab.id, tab.pinned, title))
        });
        let Some((id, pinned, title)) = target else {
            return;
        };
        if pinned {
            let confirm_title = i18n::text_untracked("unpin-close-title");
            let message = gds::t_untracked!("unpin-close-message", name = title);
            let primary = i18n::text_untracked("unpin-close-confirm");
            let options = ConfirmOptions {
                icon: Some(IconName::Pin),
                primary_icon: Some(IconName::X),
                destructive: false,
                items: Vec::new(),
                overflow_count: 0,
            };
            let weak = self.0.downgrade();
            self.0
                .confirm_with_options(confirm_title, message, primary, options, move || {
                    if let Some(ctx) = weak.upgrade() {
                        Navigator(&ctx).close_tab_approved(id);
                    }
                });
        } else {
            self.close_tab_approved(id);
        }
    }

    fn close_tab_approved(&self, id: u64) {
        struct RemovedOutcome {
            had_connect_prompt: bool,
            need_save_pins: bool,
            reopened_home_id: Option<u64>,
        }
        let outcome = {
            let mut state_guard = self.0.0.state.borrow_mut();
            let state = &mut *state_guard;
            let Some(index) = state.tabs.position_by_id(id) else {
                return;
            };
            let home_loc = Location::from(state.home.as_path());
            let (removed, reopened_home_id) = state.tabs.remove_or_replace(index, || {
                let home_id = state.next_tab;
                state.next_tab += 1;
                Tab::new(home_id, home_loc, &state.places, false)
            });
            let had_connect_prompt = removed.awaiting_connect_request().is_some();
            let removed_loc = removed.navigation.location().clone();
            let was_pinned = removed.pinned;
            if was_pinned {
                let still_pinned_same = state
                    .tabs
                    .iter()
                    .any(|tab| tab.pinned && tab.navigation.location() == &removed_loc);
                if !still_pinned_same {
                    state.places.set_pinned(&removed_loc, false);
                }
                let pinned_order = pinned_tab_locations(&state.tabs);
                state.places.reorder_pinned(pinned_order);
            }

            RemovedOutcome {
                had_connect_prompt,
                need_save_pins: was_pinned,
                reopened_home_id,
            }
        };

        self.cancel_open_connector_if_owned(outcome.had_connect_prompt);
        // Active remote transfers intentionally detach when their originating tab closes so they
        // remain visible and cancellable in the footer Tasks list until their lease finishes.
        if outcome.need_save_pins {
            self.0.save_places();
        }
        self.0
            .chrome()
            .address_presentation
            .set(AddressPresentation::Breadcrumbs);
        let rows = Rows(self.0);
        rows.sync_active_chrome();
        self.0.update_selection(|_| {});
        self.0.changed();
        if let Some(home_id) = outcome.reopened_home_id {
            self.refresh_tab(home_id);
        } else {
            rows.restore_active_scroll();
        }
        self.0.focus_content();
    }

    pub(in crate::pages::workspace) fn toggle_pin(&self, index: usize) {
        let changed = {
            let mut state = self.0.0.state.borrow_mut();
            if let Some((loc, now_pinned)) = state.tabs.toggle_pin(index) {
                let still_pinned_same = state
                    .tabs
                    .iter()
                    .any(|tab| tab.pinned && tab.navigation.location() == &loc);
                state
                    .places
                    .set_pinned(&loc, now_pinned || still_pinned_same);
                let order = pinned_tab_locations(&state.tabs);
                state.places.reorder_pinned(order);
                true
            } else {
                false
            }
        };
        if changed {
            self.0.save_places();
            self.0.changed();
        }
    }

    pub(in crate::pages::workspace) fn reorder_tab(&self, from: usize, to: usize) {
        let moved_pinned = {
            let mut state = self.0.0.state.borrow_mut();
            let Some(was_pinned) = state.tabs.reorder(from, to) else {
                return;
            };
            if was_pinned {
                let order = pinned_tab_locations(&state.tabs);
                state.places.reorder_pinned(order);
            }
            was_pinned
        };
        if moved_pinned {
            self.0.save_places();
        }
        self.0.changed();
    }

    pub(in crate::pages::workspace) fn filter(&self, value: String) {
        self.0.reset_typeahead();
        let id = {
            let mut state = self.0.0.state.borrow_mut();
            let tab = state.tab_mut();
            if tab.navigation.view().filter == value {
                return;
            }
            tab.navigation.view_mut().filter = value.clone();
            tab.id
        };
        self.0.inputs().filter.set(value.clone());
        if self.update_recursive_search_query(id, &value) {
            return;
        }
        Rows(self.0).reproject(id);
        EnrichmentRunner(self.0).enrich_directory(id);
    }

    pub(in crate::pages::workspace) fn toggle_view(&self) {
        let Some(id) = ({
            let mut state = self.0.0.state.borrow_mut();
            let tab = state.tab_mut();
            if tab.is_recursive_search_active()
                || !LocationCapabilities::for_location(tab.navigation.location()).supports_grid
            {
                None
            } else {
                let next_mode = match tab.mode {
                    ViewMode::List => ViewMode::Grid,
                    ViewMode::Grid => ViewMode::List,
                };
                tab.mode = next_mode;
                let loc = tab.navigation.location().clone();
                let id = tab.id;
                state.places.set_view_mode(loc, next_mode);
                Some(id)
            }
        }) else {
            return;
        };
        self.0.save_places();
        self.0.changed();
        EnrichmentRunner(self.0).enrich_directory(id);
    }

    pub(in crate::pages::workspace) fn favorite(&self) {
        let (mutated, selection_cleared) = {
            let mut state = self.0.0.state.borrow_mut();
            toggle_tab_or_selected_favorite(&mut state)
        };
        if !mutated {
            return;
        }
        self.0.save_places();
        self.refresh_favorites_tabs();
        if selection_cleared {
            self.0.update_selection(|_| {});
        }
        self.0.changed();
    }

    pub(in crate::pages::workspace) fn refresh_favorites_tabs(&self) {
        let ids: Vec<u64> = self.0.read_untracked(|state| {
            state
                .tabs
                .iter()
                .filter(|tab| matches!(tab.navigation.location(), Location::Favorites))
                .map(|tab| tab.id)
                .collect()
        });
        for id in ids {
            self.refresh_tab(id);
        }
    }

    pub(in crate::pages::workspace) fn refresh_remote_locations(
        &self,
        addresses: &[gds::service::remote::Address],
    ) {
        if addresses.is_empty() {
            return;
        }
        let ids: Vec<u64> = self.0.read_untracked(|state| {
            state
                .tabs
                .iter()
                .filter(|tab| {
                    matches!(
                        tab.navigation.location(),
                        Location::Remote(addr) if addresses.iter().any(|target| target == addr)
                    )
                })
                .map(|tab| tab.id)
                .collect()
        });
        for id in ids {
            self.refresh_tab(id);
        }
    }
}

fn selected_place_for_favorite(tab: &Tab) -> Option<(RowKey, Location)> {
    if !matches!(
        tab.navigation.location(),
        Location::Recent | Location::Favorites | Location::Tags(_)
    ) {
        return None;
    }
    tab.selected().into_iter().find_map(|row| {
        let key = row.key();
        let loc = match row {
            Row::Place(loc) => Some(loc),
            Row::File(entry) => Some(Location::from(entry.path.as_path())),
            Row::Tag(tag) => scheme::TagAddress::new(&tag).ok().map(Location::Tags),
            _ => None,
        }?;
        Some((key, loc))
    })
}

pub(super) fn toggle_tab_or_selected_favorite(state: &mut State) -> (bool, bool) {
    let tab_loc = state.tab().navigation.location().clone();
    if matches!(
        tab_loc,
        Location::Recent | Location::Favorites | Location::Tags(_)
    ) {
        let Some((row_key, target_loc)) = selected_place_for_favorite(state.tab()) else {
            return (false, false);
        };
        state.places.toggle_favorite(target_loc.clone());
        let is_favorites_page = matches!(tab_loc, Location::Favorites);
        if is_favorites_page && !state.places.is_favorite(&target_loc) {
            state
                .tab_mut()
                .navigation
                .view_mut()
                .selection
                .remove(&row_key);
            return (true, true);
        }
        return (true, false);
    }
    if matches!(
        tab_loc,
        Location::Trash | Location::Volumes | Location::Network
    ) {
        return (false, false);
    }
    let current_loc = state
        .tab()
        .navigation
        .path()
        .map(Location::from)
        .unwrap_or(tab_loc);
    match current_loc {
        Location::Remote(address) => state.places.toggle_remote_favorite(address),
        other => state.places.toggle_favorite(other),
    }
    (true, false)
}
