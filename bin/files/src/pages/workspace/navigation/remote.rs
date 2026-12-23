//! Remote directory listing and connection-prompt orchestration for workspace tabs.

use gds::service::remote;

use super::super::{
    projection::rows::{Loaded, Rows},
    state::{
        context::Context,
        model::{Contents, Tab},
    },
};
use super::{
    loader::{finish_tab_contents_load, reject_picker_load},
    tabs::Navigator,
};
use crate::{
    entities::location::{Location, navigation::LoadRequest},
    features::connect_server::Intent,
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
        if reject_picker_load(self.0, id, &request, &Location::Remote(address.clone())) {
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

        let list_address = address.clone();
        let list_session = session.clone();
        Navigator(self.0).spawn_tab_load(
            id,
            request,
            "Load remote folder",
            false,
            move |scope, _cancel, tx| {
                drop(scope.spawn_named("List remote directory", async move {
                    let result = list_session.list(&list_address).await;
                    let _ = tx.send(result);
                }));
            },
            move |ctx, id, request, result| match result {
                Ok(listing) => {
                    let _ = finish_tab_contents_load(
                        ctx,
                        id,
                        request,
                        Location::Remote(address),
                        Contents::Remote { listing, session },
                    );
                }
                Err(error) => {
                    let _ = Rows(ctx).finish_collection_load(
                        id,
                        request,
                        Loaded::Unavailable(error.to_string()),
                    );
                }
            },
        );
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
