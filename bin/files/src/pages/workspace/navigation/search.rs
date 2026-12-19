//! Recursive local directory search orchestration, debouncing, streaming updates, and lifecycle.

use std::time::Duration;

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
    /// Activate recursive search mode on the current local directory tab and focus the query input.
    pub(in crate::pages::workspace) fn activate_recursive_search(&self) {
        let Some((id, root, query, already_active)) = self.0.read_untracked(|state| {
            let tab = state.tab();
            if !matches!(tab.contents, Contents::Directory) {
                return None;
            }
            let root = tab.navigation.path()?.to_path_buf();
            let query = tab.navigation.view().filter.clone();
            Some((tab.id, root, query, tab.search.is_some()))
        }) else {
            self.0
                .report_notice(i18n::text_untracked("search-local-only"));
            return;
        };

        if !already_active {
            self.0.update(|state| {
                if let Some(tab) = state.tab_by_id(id) {
                    tab.search = Some(SearchSession::new(root, query.clone()));
                }
            });
            self.0.inputs().recursive_search.set(true);
            if !query.trim().is_empty() {
                self.schedule_recursive_search(id, false);
            }
        }
        UiState(self.0).activate_filter();
    }

    /// Toggle recursive search mode on the active local directory tab.
    pub(in crate::pages::workspace) fn toggle_recursive_search(&self) {
        let active = self.0.read_untracked(|state| state.tab().search.is_some());
        if active {
            self.exit_recursive_search(false);
        } else {
            self.activate_recursive_search();
        }
    }

    /// Toggle `.gitignore` filtering on the active recursive search session and re-run immediately.
    pub(in crate::pages::workspace) fn toggle_search_gitignore(&self) {
        let rerun = self.0.update(|state| {
            let tab = state.tab_mut();
            let session = tab.search.as_mut()?;
            session.respect_gitignore = !session.respect_gitignore;
            session.has_active_query().then_some(tab.id)
        });
        if let Some(id) = rerun {
            self.schedule_recursive_search(id, false);
        }
    }

    /// Cancel an in-flight recursive search walk while retaining any partial hits already displayed.
    pub(in crate::pages::workspace) fn cancel_recursive_search(&self) {
        let cancelled = self.0.update(|state| {
            let Some(session) = state.tab_mut().search.as_mut() else {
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
    pub(in crate::pages::workspace) fn exit_recursive_search(&self, clear_query: bool) {
        let id = {
            let mut state = self.0.0.state.borrow_mut();
            let tab = state.tab_mut();
            let had_search = tab.search.take().is_some();
            if clear_query {
                tab.navigation.view_mut().filter.clear();
            }
            if !had_search && !clear_query {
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
            let Some(session) = tab.search.as_mut() else {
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
            query.respect_gitignore = session.respect_gitignore;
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
    let Some(session) = state.tab_by_id(id).and_then(|tab| tab.search.as_mut()) else {
        return false;
    };
    match update {
        SearchUpdate::Partial { hits, stats } => session.apply_partial(generation, hits, stats),
        SearchUpdate::Done { hits, stats } => session.apply_done(generation, hits, stats),
        SearchUpdate::Failed(error) => session.apply_failed(generation, error),
    }
}
