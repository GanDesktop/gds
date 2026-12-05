//! Network work is scoped to the active folder and navigation request.
mod state;
use super::{Mailbox, list_navigation::AfterPage, text, transport};
use crate::entities::inbox::listing::{Position, Range};
use anyhow::Context;
pub(super) use state::FolderState;
use state::SyncSummary;
use std::rc::Rc;
use zgui::prelude::*;

impl Mailbox {
    pub(super) fn apply_page(
        self,
        page: transport::Page,
        range: crate::entities::inbox::listing::Range,
        cached: bool,
    ) {
        let list_focused = zgui::view::focused_node()
            .get_untracked()
            .is_some_and(|id| self.listing.viewport.contains(id));
        if self.reader.replace_messages(page.messages) {
            self.files.selection_changed();
        }
        if self.folder.epoch.get_untracked() != Some(page.uid_validity) {
            self.organize.reset();
        }
        self.organize.constrain(self.organize.visible(self));
        self.listing.range.set(range);
        self.folder.epoch.set(Some(page.uid_validity));
        if self.reconcile_filter() && list_focused {
            self.listing.focus_row(self.reader.selected.get_untracked());
        }
        self.folder.sync_summary.set(Some(SyncSummary {
            cached,
            count: page.mailbox_count,
            skipped: page.skipped,
            unavailable: page.unavailable_pins,
        }));
        self.status.set(String::new());
    }

    pub(super) fn load_folders(self, online: bool) {
        let account = self.account.get_value();
        self.tasks.run_blocking(
            "Read saved IMAP folders",
            move || transport::folders(&account, false),
            move |result| {
                if let Ok(folders) = result {
                    self.folder.available.set(folders);
                }
                if online {
                    self.discover_folders();
                }
            },
        );
    }

    fn discover_folders(self) {
        let account = self.account.get_value();
        self.tasks.run_blocking(
            "Discover IMAP folders",
            move || transport::folders(&account, true),
            move |result| match result {
                Ok(folders) => {
                    let active = self.folder.active.get_untracked();
                    let gone = active != "INBOX"
                        && !folders
                            .iter()
                            .any(|item| item.name == active && item.selectable);
                    self.folder.available.set(folders);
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
        let changed = self.folder.active.get_untracked() != folder;
        if changed {
            self.remember_folder();
        }
        self.archive.close();
        self.conversations.close();
        self.profiles.previous_search.set(None);
        self.close_subpage();
        self.search.leave();
        self.draft.visible.set(false);
        self.reader.showing_reader.set(false);
        if !changed {
            self.restore_list();
            return;
        }
        let bookmark = self.bookmark(&folder);
        self.reset_folder(folder);
        let sync_after = !self.offline.get_untracked();
        if let Some(bookmark) = bookmark {
            self.listing.order.set(bookmark.order);
            self.read_position(
                bookmark.position,
                sync_after,
                None,
                AfterPage::Restore(bookmark),
            );
        } else {
            self.reload_list(sync_after);
        }
    }

    fn reset_folder(self, folder: String) {
        self.organize.reset();
        self.restore_order(&folder);
        self.folder.active.set(folder);
        self.folder.request.update(|r| *r += 1);
        self.folder.epoch.set(None);
        self.reader.messages.set(Rc::new(Vec::new()));
        self.reader.revision.update(|r| *r += 1);
        self.listing.range.set(Range::default());
        self.listing.reset_scroll();
        self.folder.filter.set(String::new());
        self.select(0);
    }

    pub(super) fn receive(self) {
        self.offline.set(false);
        self.draft.queue.reconnect(self);
        if !self.account.with_value(|account| account.has_incoming()) {
            self.status.set(text("mail-config-imap"));
            return;
        }
        if self.search.is_open_untracked() {
            self.search.refresh_scope(self);
            return;
        }
        self.discover_folders();
        self.sync.request(self, None);
    }

    pub(super) fn reload_list(self, sync_after: bool) {
        self.read_position(self.current_position(), sync_after, None, AfterPage::Keep);
    }
    pub(super) fn refreshed_page(self, unavailable: Vec<String>) {
        self.read_position(
            self.current_position(),
            false,
            Some(unavailable),
            AfterPage::Keep,
        );
    }
    pub(super) fn read_position(
        self,
        position: Position,
        sync_after: bool,
        refreshed: Option<Vec<String>>,
        after: AfterPage,
    ) {
        let id = self.folder.begin_request();
        let folder = self.folder.active.get_untracked();
        let account = self.account.get_value();
        let order = self.listing.order.get_untracked();
        let intent = self.folder.selection_intent.get_untracked();
        self.tasks.run_blocking(
            "Read sorted mailbox",
            move || transport::ordered_page(&account, &folder, order, position),
            move |result| {
                if self.folder.request.get_untracked() != id {
                    return;
                }
                self.folder.fetching.set(false);
                match result {
                    Ok(Some((mut page, range))) => {
                        let cached = refreshed.is_none();
                        page.unavailable_pins = refreshed.unwrap_or_default();
                        if position.anchor.is_some()
                            && self.folder.selection_intent.get_untracked() != intent
                        {
                            // A click while the worker was ranking headers takes precedence.
                            self.reload_list(sync_after);
                            return;
                        }
                        let previous = self.reader.selected.get_untracked();
                        let previous_start = self.listing.range.get_untracked().start;
                        self.apply_page(page, range, cached);
                        let selected = self.reader.selected.get_untracked();
                        if position.anchor.is_some()
                            && (selected != previous || range.start != previous_start)
                        {
                            self.listing.reveal_row(selected);
                        }
                        if let AfterPage::Restore(bookmark) = after {
                            self.restore_bookmark(bookmark);
                        }
                        if let AfterPage::OpenEdge(next) | AfterPage::FocusEdge(next) = after
                            && self.folder.selection_intent.get_untracked() == intent
                        {
                            let len = self.reader.messages.with_untracked(|m| m.len());
                            if len > 0 {
                                let i = if next { 0 } else { len - 1 };
                                if matches!(after, AfterPage::OpenEdge(_)) {
                                    self.open_message(i);
                                    self.listing.reveal_row(i);
                                } else if self.is_mail_folder() {
                                    self.select(i);
                                    self.listing.focus_row(i);
                                }
                            }
                        }
                    }
                    Ok(None) => self.status.set(text("mail-no-cache")),
                    Err(e) => self
                        .status
                        .set(format!("{} · {e:#}", text("mail-cache-error"))),
                }
                if sync_after {
                    self.sync.request(self, None);
                }
            },
        );
    }
    pub(super) fn download_selected(self) {
        self.download_then(|| {});
    }
    pub(super) fn download_then(self, done: impl FnOnce() + 'static) {
        let Some((epoch, uid)) = self.reader.messages.with_untracked(|ms| {
            ms.get(self.reader.selected.get_untracked())
                .filter(|m| !m.body_cached)
                .and_then(|m| m.remote_id)
        }) else {
            return;
        };
        if self.offline.get_untracked() {
            self.status.set(text("mail-body-offline"));
            return;
        }
        let folder = self.folder.active.get_untracked();
        let request = self.folder.request.get_untracked();
        let position = self.current_position();
        let order = self.listing.order.get_untracked();
        let account = self.account.get_value();
        self.files.start_body(
            move |control| {
                let raw =
                    transport::body_transfer(&account, &folder, epoch, uid, true, Some(control))?;
                let mut page = transport::ordered_page(&account, &folder, order, position)?;
                if let Some((current, _)) = &mut page {
                    current.display_original(epoch, uid, &raw)?;
                }
                Ok(page)
            },
            move |result| {
                if result.is_some() {
                    self.folder.sync_revision.update(|v| *v += 1);
                }
                if self.folder.request.get_untracked() != request
                    || self.reader.messages.with_untracked(|ms| {
                        ms.get(self.reader.selected.get_untracked())
                            .and_then(|m| m.remote_id)
                    }) != Some((epoch, uid))
                {
                    return;
                }
                match result {
                    Some((page, range)) => {
                        self.apply_page(page, range, true);
                        done();
                    }
                    None => self.status.set(text("mail-no-cache")),
                }
            },
        );
    }

    pub(super) fn locate_message(self, key: String, folder: String, epoch: u32, uid: u32) {
        let same_account = self
            .account
            .with_value(|account| account.incoming_key().is_ok_and(|source| source == key));
        let request = self.folder.begin_request();
        let intent = self.folder.selection_intent.get_untracked();
        let composing = self.draft.visible.get_untracked();
        self.tasks.run_blocking(
            "Resolve source account",
            move || {
                crate::features::search::sources()?
                    .remove(&key)
                    .ok_or_else(|| anyhow::anyhow!("The source account is no longer enabled"))
            },
            move |result| {
                if self.folder.request.get_untracked() != request {
                    return;
                }
                self.folder.fetching.set(false);
                if self.folder.selection_intent.get_untracked() != intent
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
        self.archive.close();
        let id = self.folder.begin_request();
        let target = folder.clone();
        let order = self.listing.order.get_untracked();
        let selection_intent = self.folder.selection_intent.get_untracked();
        let was_composing = self.draft.visible.get_untracked();
        let account = self.account.get_value();
        self.tasks.run_blocking(
            "Open cached search result",
            move || {
                transport::ordered_page(
                    &account,
                    &target,
                    order,
                    Position {
                        start: 0,
                        anchor: Some((epoch, uid)),
                        require_anchor: true,
                    },
                )?
                .context("Missing cached folder")
            },
            move |result| {
                if self.folder.request.get_untracked() != id {
                    return;
                }
                self.folder.fetching.set(false);
                if self.folder.selection_intent.get_untracked() != selection_intent
                    || self.draft.visible.get_untracked() != was_composing
                {
                    return;
                }
                match result {
                    Ok((page, range)) => {
                        let Some(index) = page
                            .messages
                            .iter()
                            .position(|m| m.remote_id == Some((epoch, uid)))
                        else {
                            return;
                        };
                        if folder != self.folder.active.get_untracked() {
                            self.remember_folder();
                        }
                        self.reset_folder(folder);
                        self.draft.visible.set(false);
                        self.apply_page(page, range, true);
                        self.open_message(index);
                        self.listing.reveal_row(index);
                    }
                    Err(error) => self
                        .status
                        .set(format!("{} · {error:#}", text("mail-cache-error"))),
                }
            },
        );
    }
}
