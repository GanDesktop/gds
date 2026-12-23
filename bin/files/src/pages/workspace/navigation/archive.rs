//! Archive directory indexing, password-prompt retry, and cancellation orchestration.

use gds::service::archive::{self, ArchiveAddress, Error as ArchiveError};

use super::super::{
    projection::rows::{Loaded, Rows},
    state::{
        context::Context,
        model::{ArchiveRow, Contents, Tab},
    },
};
use super::{
    loader::{clear_aborted_load, finish_tab_contents_load, reject_picker_load},
    tabs::Navigator,
};
use crate::{
    entities::location::{Location, navigation::LoadRequest},
    shared::i18n,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ArchivePromptCancelAction {
    Stale,
    Cancelled,
    FallbackHostParent(Location),
}

pub(super) fn archive_fallback_location(address: &ArchiveAddress) -> Option<Location> {
    address
        .archive_path()
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .map(Location::from)
}

pub(super) fn apply_archive_password_cancelled(
    tab: &mut Tab,
    request: &LoadRequest,
) -> ArchivePromptCancelAction {
    if !tab.navigation.is_current_request(request) {
        return ArchivePromptCancelAction::Stale;
    }
    tab.navigation.cancel_pending();
    tab.clear_load_work(request.id());
    if let Location::Archive(address) = tab.navigation.location()
        && !matches!(tab.contents, Contents::Archive { .. })
        && let Some(parent) = archive_fallback_location(address)
    {
        ArchivePromptCancelAction::FallbackHostParent(parent)
    } else {
        ArchivePromptCancelAction::Cancelled
    }
}

pub(in crate::pages::workspace) struct ArchiveLoader<'a>(pub &'a Context);

impl ArchiveLoader<'_> {
    pub(in crate::pages::workspace) fn load_archive(
        &self,
        id: u64,
        request: LoadRequest,
        address: ArchiveAddress,
    ) {
        if reject_picker_load(self.0, id, &request, &Location::Archive(address.clone())) {
            return;
        }

        let cache = self.0.services().archives.clone();
        let cached_password = cache.password(address.archive_path());
        let open_path = address.archive_path().to_path_buf();
        Navigator(self.0).spawn_tab_load(
            id,
            request,
            "Load archive",
            false,
            move |scope, cancel, tx| {
                drop(scope.spawn_blocking_named("Index archive", move || {
                    let result = cache.open_index(&open_path, cached_password.as_deref(), &cancel);
                    let _ = tx.send(result);
                }));
            },
            move |ctx, id, request, result| match result {
                Ok(index) => {
                    let Some(raw_entries) = index.list_dir(address.inner()) else {
                        let message =
                            ArchiveError::EntryNotFound(address.inner().as_str().to_owned())
                                .to_string();
                        let _ = Rows(ctx).finish_collection_load(
                            id,
                            request,
                            Loaded::Unavailable(message),
                        );
                        return;
                    };
                    let entries: Vec<ArchiveRow> = raw_entries
                        .into_iter()
                        .map(|meta| ArchiveRow {
                            address: ArchiveAddress::new(
                                address.archive_path(),
                                meta.inner_path.clone(),
                            ),
                            meta,
                        })
                        .collect();
                    if finish_tab_contents_load(
                        ctx,
                        id,
                        request,
                        Location::Archive(address.clone()),
                        Contents::Archive {
                            address: address.clone(),
                            index,
                            entries,
                        },
                    ) {
                        Navigator(ctx).start_archive_watch(id, address);
                    }
                }
                Err(ArchiveError::Cancelled) => {
                    let _ = clear_aborted_load(ctx, id, request);
                }
                Err(err @ (ArchiveError::PasswordRequired | ArchiveError::WrongPassword)) => {
                    let initial_error = if matches!(err, ArchiveError::WrongPassword) {
                        ctx.services()
                            .archives
                            .clear_password(address.archive_path());
                        Some(i18n::text_untracked("archive-password-wrong"))
                    } else {
                        None
                    };
                    let armed = {
                        let mut state = ctx.0.state.borrow_mut();
                        state.tab_by_id(id).is_some_and(|tab| {
                            if !tab.navigation.is_current_request(request) {
                                return false;
                            }
                            tab.set_awaiting_password(request.id());
                            true
                        })
                    };
                    if !armed {
                        return;
                    }
                    ctx.changed();
                    let prompt_weak = ctx.downgrade();
                    let prompt_request = request.clone();
                    let prompt_address = address.clone();
                    ctx.archive_password_prompt(
                        address.archive_path(),
                        initial_error,
                        move |response| {
                            let Some(ctx) = prompt_weak.upgrade() else {
                                return;
                            };
                            ArchiveLoader(&ctx).handle_password_response(
                                id,
                                &prompt_request,
                                prompt_address.clone(),
                                response,
                            );
                        },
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

    pub(super) fn handle_password_response(
        &self,
        id: u64,
        request: &LoadRequest,
        address: ArchiveAddress,
        response: Option<String>,
    ) {
        if let Some(password) = response {
            let still_current = self.0.read_untracked(|state| {
                state
                    .tabs
                    .by_id(id)
                    .is_some_and(|tab| tab.navigation.is_current_request(request))
            });
            if !still_current {
                return;
            }
            self.0
                .services()
                .archives
                .set_password(address.archive_path(), password);
            self.load_archive(id, request.clone(), address);
            return;
        }

        let action = {
            let mut state = self.0.0.state.borrow_mut();
            let Some(tab) = state.tab_by_id(id) else {
                return;
            };
            apply_archive_password_cancelled(tab, request)
        };
        match action {
            ArchivePromptCancelAction::Stale => {}
            ArchivePromptCancelAction::FallbackHostParent(parent) => {
                Navigator(self.0).open_in_tab(id, parent);
            }
            ArchivePromptCancelAction::Cancelled => {
                if self.0.is_active_tab(id) {
                    Rows(self.0).sync_address();
                }
                self.0.changed();
            }
        }
    }
}

#[allow(dead_code)]
fn _assert_archive_cache_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<archive::ArchiveCache>();
}

#[cfg(test)]
mod tests;
