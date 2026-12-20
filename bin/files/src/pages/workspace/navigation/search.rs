//! Recursive local directory search orchestration, debouncing, tree folding, streaming updates, and lifecycle.

use std::{path::Path, time::Duration};

use tokio::sync::mpsc;
use zgui::prelude::*;
use zgui::reactive::spawn_local;

use super::super::{
    projection::{Rows, UiState},
    state::{
        context::Context,
        model::{Contents, SearchSession},
    },
};
use super::tabs::Navigator;
use crate::{
    entities::file::directory::MimeGeneration,
    features::search::{self, SearchQuery, SearchUpdate},
    shared::i18n,
};

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(150);

impl Navigator<'_> {
    /// Enable recursive search mode on the current local directory tab without modifying input focus/selection.
    pub(in crate::pages::workspace) fn enable_recursive_search(&self) -> bool {
        enum Action {
            AlreadyActive,
            ReuseCached,
            StartSearch,
            IdleEmpty,
        }
        let Some((id, action)) = self.0.update(|state| {
            let tab = state.tab_mut();
            if !matches!(tab.contents, Contents::Directory) {
                return None;
            }
            let root = tab.navigation.path()?.to_path_buf();
            let query = tab.navigation.view().filter.clone();
            let id = tab.id;
            if tab.is_recursive_search_active() {
                return Some((id, Action::AlreadyActive));
            }
            if let Some(session) = tab.search.as_mut()
                && session.can_reuse_completed(&root, &query)
            {
                session.active = true;
                return Some((id, Action::ReuseCached));
            }
            tab.search = Some(SearchSession::new(root, query.clone()));
            let action = if query.trim().is_empty() {
                Action::IdleEmpty
            } else {
                Action::StartSearch
            };
            Some((id, action))
        }) else {
            self.0
                .report_notice(i18n::text_untracked("search-local-only"));
            return false;
        };

        match action {
            Action::AlreadyActive => {}
            Action::ReuseCached | Action::IdleEmpty => {
                self.0.inputs().recursive_search.set(true);
                Rows(self.0).reproject(id);
            }
            Action::StartSearch => {
                self.0.inputs().recursive_search.set(true);
                self.schedule_recursive_search(id, false);
                Rows(self.0).reproject(id);
            }
        }
        true
    }

    /// Activate current-folder filter mode: exits recursive search (preserving query) and focuses the filter input.
    pub(in crate::pages::workspace) fn activate_current_folder_filter(&self) {
        if self
            .0
            .read_untracked(|state| state.tab().is_recursive_search_active())
        {
            self.exit_recursive_search(false);
        }
        UiState(self.0).activate_filter();
    }

    /// Activate recursive search mode on the current local directory tab and focus the query input.
    pub(in crate::pages::workspace) fn activate_recursive_search(&self) {
        if self.enable_recursive_search() {
            UiState(self.0).activate_filter();
        }
    }

    /// Toggle collapse/expand state for one directory node in the active recursive search tree.
    pub(in crate::pages::workspace) fn toggle_search_tree_dir(&self, path: &Path) {
        let changed_id = self.0.update(|state| {
            let tab = state.tab_mut();
            let id = tab.id;
            tab.active_search_mut()
                .is_some_and(|session| session.toggle_dir(path))
                .then_some(id)
        });
        if let Some(id) = changed_id {
            Rows(self.0).reproject(id);
        }
    }

    /// Explicitly expand or collapse one directory node in the active recursive search tree.
    pub(in crate::pages::workspace) fn set_search_tree_dir_collapsed(
        &self,
        path: &Path,
        collapsed: bool,
    ) -> bool {
        let changed_id = self.0.update(|state| {
            let tab = state.tab_mut();
            let id = tab.id;
            tab.active_search_mut()
                .is_some_and(|session| session.set_dir_collapsed(path, collapsed))
                .then_some(id)
        });
        if let Some(id) = changed_id {
            Rows(self.0).reproject(id);
            true
        } else {
            false
        }
    }

    /// Expand every folder branch in the active recursive search tree.
    pub(in crate::pages::workspace) fn expand_all_search_tree(&self) {
        let changed_id = self.0.update(|state| {
            let tab = state.tab_mut();
            let id = tab.id;
            tab.active_search_mut()
                .is_some_and(SearchSession::expand_all)
                .then_some(id)
        });
        if let Some(id) = changed_id {
            Rows(self.0).reproject(id);
        }
    }

    /// Collapse every folder branch in the active recursive search tree.
    pub(in crate::pages::workspace) fn collapse_all_search_tree(&self) {
        let changed_id = self.0.update(|state| {
            let tab = state.tab_mut();
            let id = tab.id;
            tab.active_search_mut()
                .is_some_and(SearchSession::collapse_all)
                .then_some(id)
        });
        if let Some(id) = changed_id {
            Rows(self.0).reproject(id);
        }
    }

    /// Cancel an in-flight recursive search walk while retaining any partial hits already displayed.
    pub(in crate::pages::workspace) fn cancel_recursive_search(&self) {
        let cancelled = self.0.update(|state| {
            let Some(session) = state.tab_mut().active_search_mut() else {
                return false;
            };
            session.cancel_run();
            true
        });
        if cancelled {
            self.0.changed();
        }
    }

    /// Leave recursive search mode on the active tab and immediately restore the ordinary directory view.
    ///
    /// When `clear_query` is `false` (switching scope back to the current folder), completed/partial
    /// hits remain cached on the tab so the subfolder count badge stays visible and toggling back
    /// restores the tree without re-scanning. When `clear_query` is `true`, the session is dropped.
    pub(in crate::pages::workspace) fn exit_recursive_search(&self, clear_query: bool) {
        let id = {
            let mut state = self.0.0.state.borrow_mut();
            let tab = state.tab_mut();
            let changed = if clear_query {
                let had_search = tab.search.take().is_some();
                let had_filter = !tab.navigation.view().filter.is_empty();
                tab.navigation.view_mut().filter.clear();
                had_search || had_filter
            } else if let Some(session) = tab.active_search_mut() {
                session.active = false;
                session.cancel_run();
                true
            } else {
                false
            };
            if !changed {
                return;
            }
            tab.id
        };
        self.0.inputs().recursive_search.set(false);
        if clear_query {
            self.0.inputs().filter.set(String::new());
            if self.0.focus().filter.is_bound() {
                self.0.focus().filter.set_value("");
            }
        }
        Rows(self.0).reproject(id);
        self.0.changed();
    }

    /// Unified close action for both current-folder filter and recursive search scopes:
    /// clears the query, restores the directory view, collapses transient filter chrome, and focuses content.
    pub(in crate::pages::workspace) fn close_filter_and_search(&self) {
        self.exit_recursive_search(true);
        self.0.inputs().filter_focused.set(false);
        self.0.inputs().footer_filter_open.set(false);
        self.0.focus_content();
    }

    /// Update the active tab's recursive search query when search mode is active.
    ///
    /// Returns `true` if handled as a recursive search update, `false` if the tab is in ordinary
    /// current-folder filter mode.
    pub(super) fn update_recursive_search_query(&self, id: u64, value: &str) -> bool {
        enum Action {
            ClearIdle,
            Run,
        }
        let action = {
            let mut state = self.0.0.state.borrow_mut();
            let Some(tab) = state.tab_by_id(id) else {
                return false;
            };
            let Some(session) = tab.search.as_mut() else {
                return false;
            };
            if !session.is_active() {
                // Query changed while viewing current-folder scope: drop stale cached recursive results.
                tab.search = None;
                return false;
            }
            session.query = value.to_owned();
            if value.trim().is_empty() {
                session.reset_idle();
                Action::ClearIdle
            } else {
                Action::Run
            }
        };
        match action {
            Action::ClearIdle => {
                Rows(self.0).reproject(id);
                true
            }
            Action::Run => {
                self.schedule_recursive_search(id, true);
                true
            }
        }
    }

    pub(super) fn schedule_recursive_search(&self, id: u64, debounce: bool) {
        let pref_show_hidden = self.0.services().preferences.snapshot().files.show_hidden;
        let setup = {
            let mut state = self.0.0.state.borrow_mut();
            let Some(tab) = state.tab_by_id(id) else {
                return;
            };
            if !matches!(tab.contents, Contents::Directory) {
                tab.search = None;
                return;
            }
            let Some(root) = tab.navigation.path().map(ToOwned::to_owned) else {
                tab.search = None;
                return;
            };
            let include_hidden = pref_show_hidden || tab.reveal_hidden;
            let Some(session) = tab.active_search_mut() else {
                return;
            };
            session.root = root.clone();
            if !session.has_active_query() {
                session.reset_idle();
                return;
            }
            let work = self.0.services().tasks.named_child("Recursive search");
            let scope = (*work).clone();
            let cancel = work.token();
            let mut query = SearchQuery::new(root, session.query.clone());
            query.include_hidden = include_hidden;
            let generation = session.begin_run(work);
            (scope, cancel, query, generation)
        };
        self.0.changed();

        let (scope, cancel, query, generation) = setup;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mime = MimeGeneration::current();
        let worker_scope = scope.clone();
        let worker_cancel = cancel.clone();
        drop(scope.spawn_named("Debounce recursive search", async move {
            if debounce
                && worker_cancel
                    .run_until_cancelled(tokio::time::sleep(SEARCH_DEBOUNCE))
                    .await
                    .is_none()
            {
                return;
            }
            if worker_cancel.is_cancelled() {
                return;
            }
            drop(
                worker_scope.spawn_blocking_named("Recursive directory search", move || {
                    search::run_search(query, mime, worker_cancel, tx);
                }),
            );
        }));

        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                while let Some(first) = rx.recv().await {
                    let msg = search::coalesce_update(first, &mut rx);
                    let Some(ctx) = weak.upgrade() else {
                        return;
                    };
                    let terminal =
                        matches!(msg, SearchUpdate::Done { .. } | SearchUpdate::Failed(_));
                    let applied = apply_search_update(&ctx, id, generation, msg);
                    if applied {
                        Rows(&ctx).reproject(id);
                    }
                    if terminal || !applied {
                        return;
                    }
                }
                if let Some(ctx) = weak.upgrade() {
                    let cleared = {
                        let mut state = ctx.0.state.borrow_mut();
                        state
                            .tab_by_id(id)
                            .and_then(|tab| tab.search.as_mut())
                            .is_some_and(|session| session.clear_aborted(generation))
                    };
                    if cleared {
                        ctx.changed();
                    }
                }
            }));
        });
    }
}

fn apply_search_update(ctx: &Context, id: u64, generation: u64, update: SearchUpdate) -> bool {
    let mut state = ctx.0.state.borrow_mut();
    let Some(session) = state.tab_by_id(id).and_then(|tab| tab.active_search_mut()) else {
        return false;
    };
    match update {
        SearchUpdate::Partial { hits, stats } => session.apply_partial(generation, hits, stats),
        SearchUpdate::Done { hits, stats } => session.apply_done(generation, hits, stats),
        SearchUpdate::Failed(error) => session.apply_failed(generation, error),
    }
}
