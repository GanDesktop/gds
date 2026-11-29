//! Network work is scoped to the active folder and navigation request.
use super::{Mailbox, text, transport};
use std::rc::Rc;
use zgui::prelude::*;

impl Mailbox {
    pub(super) fn load_folders(self, online: bool) {
        let account = self.account.get_value();
        self.run_blocking(
            "Read saved IMAP folders",
            move || transport::folders(&account, false),
            move |result| {
                if let Ok(folders) = result {
                    self.folders.set(folders);
                }
                if online {
                    self.discover_folders();
                }
            },
        );
    }

    fn discover_folders(self) {
        let account = self.account.get_value();
        self.run_blocking(
            "Discover IMAP folders",
            move || transport::folders(&account, true),
            move |result| match result {
                Ok(folders) => {
                    let active = self.active_folder.get_untracked();
                    let gone = active != "INBOX"
                        && !folders
                            .iter()
                            .any(|item| item.name == active && item.selectable);
                    self.folders.set(folders);
                    if gone {
                        self.switch_folder("INBOX".into());
                    }
                }
                Err(error) => self
                    .status
                    .set(format!("{} · {error:#}", text("mail-folders"))),
            },
        );
    }

    pub(super) fn switch_folder(self, folder: String) {
        self.conversations.close();
        self.profiles.previous_search.set(None);
        self.profiles.close();
        self.search.leave();
        self.draft.visible.set(false);
        self.showing_reader.set(false);
        if self.active_folder.get_untracked() == folder {
            return;
        }
        self.reset_folder(folder);
        self.load_cached(vec![None], !self.offline.get_untracked());
    }

    fn reset_folder(self, folder: String) {
        self.organize.reset();
        self.active_folder.set(folder);
        self.request.update(|r| *r += 1);
        self.epoch.set(None);
        self.messages.set(Rc::new(Vec::new()));
        self.revision.update(|r| *r += 1);
        self.history.set(vec![None]);
        self.next_before.set(None);
        self.filter.set(String::new());
        self.select(0);
    }

    pub(super) fn request_id(self) -> u64 {
        let id = self.request.get_untracked() + 1;
        self.request.set(id);
        self.fetching.set(true);
        id
    }

    pub(super) fn receive(self) {
        self.draft.queue.reconnect(self);
        if !self.account.with_value(|account| account.has_incoming()) {
            self.status.set(text("mail-config-imap"));
            return;
        }
        self.offline.set(false);
        if self.search.is_open_untracked() {
            self.search.refresh_scope(self);
            return;
        }
        self.discover_folders();
        self.sync_page(vec![None]);
    }

    fn sync_page(self, history: Vec<Option<u32>>) {
        let id = self.request_id();
        let before = history.last().copied().flatten();
        let folder = self.active_folder.get_untracked();
        let check_watched = before.is_none() && folder.eq_ignore_ascii_case("INBOX");
        self.status.set(text("mail-receiving"));
        let account = self.account.get_value();
        self.run_blocking(
            "Synchronize IMAP folder",
            move || transport::refresh_folder(&account, &folder, before),
            move |result| {
                if result.is_ok() {
                    if check_watched {
                        self.conversations.notify_new(self);
                    }
                    self.sync_revision.update(|v| *v += 1);
                }
                if self.request.get_untracked() != id {
                    return;
                }
                self.fetching.set(false);
                match result {
                    Ok(page) => {
                        if before.is_some() && page.messages.is_empty() && page.mailbox_count > 0 {
                            let mut previous = history;
                            previous.pop();
                            self.load_cached(previous, false);
                        } else {
                            let restart = page.mailbox_count == 0
                                || self.epoch.get_untracked() != Some(page.uid_validity);
                            self.apply_page(
                                page,
                                if restart { vec![None] } else { history },
                                false,
                            );
                        }
                    }
                    Err(error) => self
                        .status
                        .set(format!("{} · {error:#}", text("mail-refresh-failed"))),
                }
            },
        );
    }

    pub(super) fn load_cached(self, history: Vec<Option<u32>>, sync_after: bool) {
        let id = self.request_id();
        let folder = self.active_folder.get_untracked();
        let before = history.last().copied().flatten();
        let online = !self.offline.get_untracked();
        let account = self.account.get_value();
        self.run_blocking(
            "Read saved mailbox",
            move || transport::page(&account, &folder, before, online),
            move |result| {
                if self.request.get_untracked() != id {
                    return;
                }
                self.fetching.set(false);
                match result {
                    Ok(Some(page))
                        if before.is_some()
                            && self.epoch.get_untracked() != Some(page.uid_validity) =>
                    {
                        self.load_cached(vec![None], sync_after);
                        return;
                    }
                    Ok(Some(page)) if !page.messages.is_empty() || before.is_none() => {
                        self.apply_page(page, history.clone(), true)
                    }
                    Ok(_) => self.status.set(text("mail-no-cache")),
                    Err(error) => self
                        .status
                        .set(format!("{} · {error:#}", text("mail-cache-error"))),
                }
                if sync_after {
                    self.sync_page(history);
                }
            },
        );
    }

    pub(super) fn download_selected(self) {
        let Some((epoch, uid)) = self.messages.with_untracked(|ms| {
            ms.get(self.selected.get_untracked())
                .filter(|m| !m.body_cached)
                .and_then(|m| m.remote_id)
        }) else {
            return;
        };
        if self.offline.get_untracked() {
            self.status.set(text("mail-body-offline"));
            return;
        }
        let folder = self.active_folder.get_untracked();
        let request = self.request.get_untracked();
        let history = self.history.get_untracked();
        let before = history.last().copied().flatten();
        self.status.set(text("mail-body-loading"));
        let account = self.account.get_value();
        self.run_blocking(
            "Download original message",
            move || {
                let raw = transport::body(&account, &folder, epoch, uid, true)?;
                let mut page = transport::page(&account, &folder, before, true)?;
                if let Some(current) = &mut page {
                    current.display_original(epoch, uid, &raw)?;
                }
                Ok(page)
            },
            move |result| {
                if matches!(&result, Ok(Some(_))) {
                    self.sync_revision.update(|v| *v += 1);
                }
                if self.request.get_untracked() != request
                    || self.messages.with_untracked(|ms| {
                        ms.get(self.selected.get_untracked())
                            .and_then(|m| m.remote_id)
                    }) != Some((epoch, uid))
                {
                    return;
                }
                match result {
                    Ok(Some(page)) => {
                        self.apply_page(page, history, true);
                    }
                    Ok(None) => self.status.set(text("mail-no-cache")),
                    Err(error) => self
                        .status
                        .set(format!("{} · {error:#}", text("mail-body-error"))),
                }
            },
        );
    }

    pub(super) fn locate_message(self, key: String, folder: String, epoch: u32, uid: u32) {
        let same_account = self
            .account
            .with_value(|account| account.incoming_key().is_ok_and(|source| source == key));
        let request = self.request_id();
        let intent = self.selection_intent.get_untracked();
        let composing = self.draft.visible.get_untracked();
        self.run_blocking(
            "Resolve source account",
            move || {
                crate::features::search::sources()?
                    .remove(&key)
                    .ok_or_else(|| anyhow::anyhow!("The source account is no longer enabled"))
            },
            move |result| {
                if self.request.get_untracked() != request {
                    return;
                }
                self.fetching.set(false);
                if self.selection_intent.get_untracked() != intent
                    || self.draft.visible.get_untracked() != composing
                {
                    return;
                }
                match result {
                    Ok(_) if same_account => self.open_cached_hit(folder, epoch, uid),
                    Ok(account) => self.profiles.navigate(account, folder, epoch, uid),
                    Err(error) => {
                        if let Some(state) = self.profiles.previous_search.get_untracked() {
                            self.search.restore(self, state);
                        }
                        self.status.set(error.to_string());
                    }
                }
            },
        );
    }

    pub(super) fn open_cached_hit(self, folder: String, epoch: u32, uid: u32) {
        let id = self.request_id();
        let target = folder.clone();
        let selection_intent = self.selection_intent.get_untracked();
        let was_composing = self.draft.visible.get_untracked();
        let account = self.account.get_value();
        self.run_blocking(
            "Open cached search result",
            move || transport::containing_page(&account, &target, epoch, uid),
            move |result| {
                if self.request.get_untracked() != id {
                    return;
                }
                self.fetching.set(false);
                if self.selection_intent.get_untracked() != selection_intent
                    || self.draft.visible.get_untracked() != was_composing
                {
                    return;
                }
                match result {
                    Ok((page, history)) => {
                        let Some(index) = page
                            .messages
                            .iter()
                            .position(|m| m.remote_id == Some((epoch, uid)))
                        else {
                            return;
                        };
                        self.reset_folder(folder);
                        self.draft.visible.set(false);
                        self.apply_page(page, history, true);
                        self.open_message(index);
                    }
                    Err(error) => self
                        .status
                        .set(format!("{} · {error:#}", text("mail-cache-error"))),
                }
            },
        );
    }
}
