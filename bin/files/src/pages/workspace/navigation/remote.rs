//! Remote directory listing and connection-prompt orchestration for workspace tabs.

use gds::service::remote;
use tokio::sync::mpsc;
use zgui::reactive::spawn_local;

use super::super::{
    projection::{
        capabilities::LocationCapabilities,
        rows::{Loaded, Rows, sync_pinned_navigation},
    },
    state::{
        context::Context,
        model::{Contents, Tab},
    },
};
use super::loader::clear_aborted_load;
use crate::{
    entities::location::{
        Location,
        navigation::{LoadOutcome, LoadRequest},
    },
    features::connect_server::Intent,
    shared::i18n,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RemotePromptCancelAction {
    Stale,
    Cancelled,
    FallbackNetwork,
}

pub(super) fn apply_remote_prompt_cancelled(
    tab: &mut Tab,
    request: &LoadRequest,
) -> RemotePromptCancelAction {
    if !tab.navigation.is_current_request(request) {
        return RemotePromptCancelAction::Stale;
    }
    tab.navigation.cancel_pending();
    tab.clear_load_work(request.id());
    let unopened_remote = matches!(tab.navigation.location(), Location::Remote(_))
        && !matches!(tab.contents, Contents::Remote { .. });
    if unopened_remote {
        RemotePromptCancelAction::FallbackNetwork
    } else {
        RemotePromptCancelAction::Cancelled
    }
}

pub(in crate::pages::workspace) struct RemoteLoader<'a>(pub &'a Context);

impl RemoteLoader<'_> {
    pub(in crate::pages::workspace) fn load_remote(
        &self,
        id: u64,
        request: LoadRequest,
        address: remote::Address,
        on_fallback_network: fn(&Context, u64),
    ) {
        let in_picker = self.0.read_untracked(|state| state.picker.is_some());
        if in_picker
            && !LocationCapabilities::for_location(&Location::Remote(address.clone()))
                .allowed_in_picker
        {
            let applied = {
                let mut state = self.0.0.state.borrow_mut();
                state.tab_by_id(id).is_some_and(|tab| {
                    if !tab.navigation.is_current_request(&request) {
                        return false;
                    }
                    tab.navigation.cancel_pending();
                    tab.clear_load_work(request.id());
                    true
                })
            };
            if applied {
                self.0
                    .report_notice(i18n::text_untracked("remote-picker-local"));
                if self.0.is_active_tab(id) {
                    Rows(self.0).sync_address();
                }
                self.0.changed();
            }
            return;
        }

        let Some(session) = self.0.services().connector.session(&address) else {
            let armed = {
                let mut state = self.0.0.state.borrow_mut();
                state.tab_by_id(id).is_some_and(|tab| {
                    if !tab.navigation.is_current_request(&request) {
                        return false;
                    }
                    tab.set_awaiting_connect(request.id());
                    true
                })
            };
            if !armed {
                return;
            }
            self.0.changed();
            let weak = self.0.downgrade();
            let prompt_request = request.clone();
            self.0
                .services()
                .connector
                .prompt(Some(address), Intent::Open, move |result| {
                    let Some(ctx) = weak.upgrade() else {
                        return;
                    };
                    RemoteLoader(&ctx).handle_prompt_result(
                        id,
                        &prompt_request,
                        result,
                        on_fallback_network,
                    );
                });
            return;
        };

        let scope = {
            let mut state = self.0.0.state.borrow_mut();
            let Some(tab) = state.tab_by_id(id) else {
                return;
            };
            if !tab.navigation.is_current_request(&request) {
                return;
            }
            let work = self.0.services().tasks.named_child("Load remote folder");
            let scope = (*work).clone();
            tab.set_load_work(request.id(), work);
            scope
        };
        self.0.changed();

        let (tx, mut rx) = mpsc::unbounded_channel();
        let list_address = address.clone();
        let list_session = session.clone();
        drop(scope.spawn_named("List remote directory", async move {
            let result = list_session.list(&list_address).await;
            let _ = tx.send(result);
        }));

        let weak = self.0.downgrade();
        self.0.services().owner.with(|| {
            drop(spawn_local(async move {
                let Some(result) = rx.recv().await else {
                    if let Some(ctx) = weak.upgrade() {
                        clear_aborted_load(&ctx, id, &request);
                    }
                    return;
                };
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                match result {
                    Ok(listing) => {
                        let mut need_save = false;
                        let applied_loc = ctx.update(|state| {
                            let tab = state.tab_by_id(id)?;
                            let prior_pin = tab.pinned.then(|| tab.navigation.location().clone());
                            match tab.navigation.finish_load(&request, Ok(None)) {
                                Ok(LoadOutcome::Applied) => {
                                    tab.clear_load_work(request.id());
                                    tab.enrichment = None;
                                    tab.contents = Contents::Remote { listing, session };
                                    let loc = Location::Remote(address);
                                    if request.records_recent() {
                                        state.places.record(loc.clone());
                                        need_save = true;
                                    }
                                    if let Some(old_loc) = prior_pin
                                        && sync_pinned_navigation(state, &old_loc, &loc)
                                    {
                                        need_save = true;
                                    }
                                    Some(loc)
                                }
                                Ok(LoadOutcome::Stale) | Err(_) => None,
                            }
                        });
                        if let Some(loc) = applied_loc {
                            if need_save {
                                ctx.save_places();
                            }
                            let rows = Rows(&ctx);
                            rows.apply_location_view_settings(id, &loc);
                            rows.reproject(id);
                            rows.restore_active_scroll_if(id);
                        }
                    }
                    Err(error) => {
                        let _ = Rows(&ctx).finish_collection_load(
                            id,
                            &request,
                            Loaded::Unavailable(error.to_string()),
                        );
                    }
                }
            }));
        });
    }

    pub(super) fn handle_prompt_result(
        &self,
        id: u64,
        request: &LoadRequest,
        result: Result<remote::Address, String>,
        on_fallback_network: fn(&Context, u64),
    ) {
        match result {
            Ok(connected) => {
                let still_current = self.0.read_untracked(|state| {
                    state
                        .tabs
                        .iter()
                        .find(|tab| tab.id == id)
                        .is_some_and(|tab| tab.navigation.is_current_request(request))
                });
                if !still_current {
                    return;
                }
                self.load_remote(id, request.clone(), connected, on_fallback_network);
            }
            Err(error) if error.is_empty() => {
                let action = {
                    let mut state = self.0.0.state.borrow_mut();
                    let Some(tab) = state.tab_by_id(id) else {
                        return;
                    };
                    apply_remote_prompt_cancelled(tab, request)
                };
                match action {
                    RemotePromptCancelAction::Stale => {}
                    RemotePromptCancelAction::FallbackNetwork => on_fallback_network(self.0, id),
                    RemotePromptCancelAction::Cancelled => {
                        if self.0.is_active_tab(id) {
                            Rows(self.0).sync_address();
                        }
                        self.0.changed();
                    }
                }
            }
            Err(error) => {
                let _ =
                    Rows(self.0).finish_collection_load(id, request, Loaded::Unavailable(error));
            }
        }
    }
}
