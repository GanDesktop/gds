//! Mailbox-scoped presentation for UID-based message and folder operations.
mod dialogs;
mod labels;
pub(super) use labels::chips;
mod junk;
mod menu;
mod rules;
mod selection;
mod sieve;

use super::{Mailbox, text};
use crate::{
    entities::inbox::Folder,
    features::transport::{
        actions::{self, Action, Entry, State},
        roles::{self, Mappings, Role},
    },
};
use selection::Selection;
use zgui::prelude::*;

#[derive(Clone)]
pub(super) struct Targets {
    folder: String,
    epoch: u32,
    uids: Vec<u32>,
}
#[derive(Clone)]
enum Dialog {
    Junk(crate::features::transport::junk::Status),
    JunkLoading(uuid::Uuid),
    Rules(rules::Panel),
    Sieve(sieve::Panel),
    Manage,
    Labels(Targets, crate::entities::inbox::labels::Choices),
    Pick(Purpose),
    Name(Option<String>, Option<Purpose>),
    History,
}
enum Mutation {
    Mail(Action),
    Training(crate::features::transport::junk::Verdict),
}
impl From<Action> for Mutation {
    fn from(a: Action) -> Self {
        Self::Mail(a)
    }
}
impl From<crate::features::transport::junk::Verdict> for Mutation {
    fn from(v: crate::features::transport::junk::Verdict) -> Self {
        Self::Training(v)
    }
}
#[derive(Clone)]
enum Purpose {
    Move(Targets, bool),
    Map(Role, Option<Targets>),
}
#[derive(Clone)]
struct Removal {
    target: Targets,
    whole: bool,
}
#[derive(Clone, Copy)]
pub(super) struct Organize {
    selection: RwSignal<Selection, LocalStorage>,
    mapped: RwSignal<Mappings, LocalStorage>,
    mappings_loaded: RwSignal<bool>,
    journal: RwSignal<Vec<Entry>, LocalStorage>,
    dialog: RwSignal<Option<Dialog>, LocalStorage>,
    removal: RwSignal<Option<Removal>, LocalStorage>,
    name: RwSignal<String, LocalStorage>,
    notice: RwSignal<String>,
    busy: RwSignal<bool>,
    embedded: RwSignal<bool>,
}
impl Organize {
    pub(super) fn new() -> Self {
        Self {
            selection: RwSignal::new_local(Selection::default()),
            mapped: RwSignal::new_local(Mappings::default()),
            mappings_loaded: RwSignal::new(false),
            journal: RwSignal::new_local(Vec::new()),
            dialog: RwSignal::new_local(None),
            removal: RwSignal::new_local(None),
            name: RwSignal::new_local(String::new()),
            notice: RwSignal::new(String::new()),
            busy: RwSignal::new(false),
            embedded: RwSignal::new(false),
        }
    }
    pub(super) fn initialize(self, mail: Mailbox) {
        if !mail.account.with_value(|a| a.has_incoming()) {
            return;
        }
        let account = mail.account.get_value();
        mail.tasks.run_blocking(
            "Load special mailbox settings",
            move || roles::load(&account),
            move |result| match result {
                Ok(roles) => {
                    self.mapped.set(roles);
                    self.mappings_loaded.set(true);
                }
                Err(e) => mail.status.set(e.to_string()),
            },
        );
        self.refresh(mail);
    }
    pub(super) fn reset(self) {
        self.selection.set(Selection::default());
    }
    pub(super) fn constrain(self, uids: Vec<u32>) {
        self.selection.update(|s| s.constrain(&uids));
    }
    pub(super) fn in_selection(self) -> bool {
        self.selection.with(|s| s.active)
    }
    pub(super) fn picked(self, uid: u32) -> bool {
        self.selection.with(|s| s.chosen.contains(&uid))
    }
    pub(super) fn visible(self, mail: Mailbox) -> Vec<u32> {
        let messages = mail.reader.messages.get_untracked();
        let visible = mail.matching_indices(&messages, &mail.folder.filter.get_untracked());
        visible
            .into_iter()
            .filter_map(|idx| messages[idx].remote_id.map(|(_, u)| u))
            .collect()
    }
    pub(super) fn click(self, mail: Mailbox, index: usize, modifiers: Modifiers) {
        let id = mail
            .reader
            .messages
            .with_untracked(|m| m.get(index).and_then(|m| m.remote_id));
        if let Some((_, uid)) = id {
            if modifiers.shift()
                || modifiers.control()
                || self.selection.with_untracked(|s| s.active)
            {
                let visible = self.visible(mail);
                let current = mail.reader.messages.with_untracked(|m| {
                    m.get(mail.reader.selected.get_untracked())
                        .and_then(|m| m.remote_id)
                        .map(|(_, u)| u)
                });
                self.selection.update(|s| {
                    s.initial_anchor(current);
                    s.pick(&visible, uid, modifiers.shift(), modifiers.control());
                });
                return;
            }
            self.selection.update(|s| s.remember(uid));
        }
        mail.open_message(index);
    }
    pub(super) fn select_page(self, mail: Mailbox) {
        let visible = self.visible(mail);
        self.selection.update(|s| {
            s.active = true;
            s.chosen = visible.into_iter().collect();
        });
    }
    pub(super) fn all_visible_selected(self, mail: Mailbox) -> bool {
        let messages = mail.reader.messages.get();
        let filter = mail.folder.filter.get();
        let visible: Vec<u32> = mail
            .matching_indices(&messages, &filter)
            .into_iter()
            .filter_map(|idx| messages[idx].remote_id.map(|(_, u)| u))
            .collect();
        !visible.is_empty()
            && self
                .selection
                .with(|s| visible.iter().all(|uid| s.chosen.contains(uid)))
    }
    pub(super) fn toggle_page(self, mail: Mailbox) {
        let visible = self.visible(mail);
        self.selection.update(|s| {
            s.active = true;
            let all = !visible.is_empty() && visible.iter().all(|uid| s.chosen.contains(uid));
            if all {
                s.chosen.clear();
            } else {
                s.chosen = visible.into_iter().collect();
            }
        });
    }
    fn targets(self, mail: Mailbox, single: bool) -> Option<Targets> {
        let epoch = mail.folder.epoch.get()?;
        let chosen = self.selection.get();
        let uids = if !single && chosen.active {
            chosen.chosen.into_iter().collect()
        } else {
            let messages = mail.reader.messages.get();
            vec![
                messages
                    .get(mail.reader.selected.get())?
                    .remote_id
                    .filter(|(e, _)| *e == epoch)?
                    .1,
            ]
        };
        (!uids.is_empty()).then(|| Targets {
            folder: mail.folder.active.get(),
            epoch,
            uids,
        })
    }
    pub(super) fn resolve(self, folders: &[Folder], role: Role) -> Option<String> {
        self.mapped.with(|m| roles::resolve(m, folders, role))
    }
    fn gmail_archive_here(mail: Mailbox, role: Role, folder: &str) -> bool {
        role == Role::Archive
            && mail
                .folder
                .available
                .with(|fs| fs.iter().any(|f| f.name == folder && f.gmail_all_mail))
    }
    pub(super) fn file_from_keyboard(self, mail: Mailbox, trash: bool) -> bool {
        if self.busy.get_untracked() || !self.mappings_loaded.get_untracked() {
            return false;
        }
        let Some(targets) = self.targets(mail, false) else {
            return false;
        };
        let role = if trash { Role::Trash } else { Role::Archive };
        if self
            .resolve(&mail.folder.available.get_untracked(), role)
            .as_deref()
            == Some(&targets.folder)
            && !Self::gmail_archive_here(mail, role, &targets.folder)
        {
            return false;
        }
        self.special(mail, role, targets);
        true
    }

    fn special(self, mail: Mailbox, role: Role, targets: Targets) {
        let folders = mail.folder.available.get_untracked();
        if let Some(folder) = self
            .mapped
            .with_untracked(|m| roles::resolve(m, &folders, role))
        {
            self.apply_role(mail, role, folder, targets);
        } else {
            self.show(Dialog::Pick(Purpose::Map(role, Some(targets))));
        }
    }
    fn apply_role(self, mail: Mailbox, role: Role, folder: String, targets: Targets) {
        if folder == targets.folder && !Self::gmail_archive_here(mail, role, &folder) {
            mail.status.set(text("mail-org-same-folder"));
            return;
        }
        if role == Role::Junk {
            self.submit(
                mail,
                targets,
                crate::features::transport::junk::Verdict::Junk,
            );
            return;
        }
        let action = if role == Role::Trash {
            Action::Trash(folder)
        } else if role == Role::Archive {
            roles::archive_action(&mail.folder.available.get_untracked(), folder)
        } else {
            Action::Move(folder)
        };
        self.submit(mail, targets, action);
    }
    fn show(self, dialog: Dialog) {
        self.notice.set(String::new());
        self.dialog.set(Some(dialog));
    }
    fn error(self, mail: Mailbox, e: anyhow::Error) {
        let detail = format!("{e:#}");
        self.notice.set(detail.clone());
        mail.status.set(detail);
    }
    fn display(self, mail: Mailbox, entries: Vec<Entry>, batch: &[i64]) {
        let mut pending = 0i64;
        let mut failed = 0i64;
        for entry in entries.iter().filter(|entry| batch.contains(&entry.id)) {
            match entry.state {
                State::Pending => pending += 1,
                State::Failed | State::Conflict | State::Uncertain => failed += 1,
                State::Applied => {}
            }
        }
        self.journal.set(entries);
        if !batch.is_empty() {
            let summary = gds::t_untracked!("mail-org-result", pending, failed);
            mail.status.set(summary.clone());
            if failed > 0 {
                gds::ui::notifications::Report::new(
                    gds::ui::notifications::Level::Warning,
                    summary,
                )
                .action(text("mail-org-history"), move || self.open_history(mail))
                .show();
            }
        }
    }
    pub(super) fn refresh(self, mail: Mailbox) {
        let account = mail.account.get_value();
        mail.tasks.run_blocking(
            "Read mailbox action history",
            move || actions::action_list(&account),
            move |result| match result {
                Ok(entries) => self.journal.set(entries),
                Err(e) => self.error(mail, e),
            },
        );
    }
    pub(in crate::pages::mailbox) fn selected_count(self) -> usize {
        self.selection.with(|s| s.chosen.len())
    }
    pub(in crate::pages::mailbox) fn attention_count(self) -> usize {
        self.journal.with(|items| {
            items
                .iter()
                .filter(|entry| {
                    matches!(
                        entry.state,
                        State::Failed | State::Conflict | State::Uncertain
                    )
                })
                .count()
        })
    }
    pub(in crate::pages::mailbox) fn open_history(self, mail: Mailbox) {
        self.show(Dialog::History);
        self.refresh(mail);
    }
    pub(in crate::pages::mailbox) fn quick_seen(self, mail: Mailbox, single: bool, seen: bool) {
        if let Some(targets) = self.targets(mail, single) {
            self.submit(mail, targets, Action::Seen(seen));
        }
    }
    pub(in crate::pages::mailbox) fn quick_star(self, mail: Mailbox, single: bool, starred: bool) {
        if let Some(targets) = self.targets(mail, single) {
            self.submit(mail, targets, Action::Star(starred));
        }
    }
    pub(in crate::pages::mailbox) fn quick_labels(self, mail: Mailbox, single: bool) {
        if let Some(targets) = self.targets(mail, single) {
            self.show_labels(mail, targets);
        }
    }
    pub(in crate::pages::mailbox) fn quick_move(self, mail: Mailbox, single: bool) {
        if let Some(targets) = self.targets(mail, single) {
            self.show(Dialog::Pick(Purpose::Move(targets, false)));
        }
    }
    pub(in crate::pages::mailbox) fn quick_archive(self, mail: Mailbox, single: bool) {
        if let Some(targets) = self.targets(mail, single) {
            self.special(mail, Role::Archive, targets);
        }
    }
    pub(in crate::pages::mailbox) fn quick_trash(self, mail: Mailbox, single: bool) {
        if let Some(targets) = self.targets(mail, single) {
            self.special(mail, Role::Trash, targets);
        }
    }
    pub(in crate::pages::mailbox) fn popover_queue_summary(self, mail: Mailbox) -> AnyView {
        use gds::ui::button::{ButtonProps, ButtonSize, ButtonVariant};
        AnyView::new(move || {
            let entries = self.journal.get();
            if entries.is_empty() {
                return AnyView::new(view! {
                    text(class = "mail-status-popover-empty") {{text("mail-org-history-empty")}}
                });
            }
            let rows = entries
                .into_iter()
                .take(8)
                .map(|entry| {
                    let state_key = match entry.state {
                        State::Pending => "mail-org-state-pending",
                        State::Applied => "mail-org-state-applied",
                        State::Failed => "mail-org-state-failed",
                        State::Conflict => "mail-org-state-conflict",
                        State::Uncertain => "mail-org-state-uncertain",
                    };
                    let entry_id = entry.id;
                    let title = format!("{} · {}", entry.folder, text(state_key));
                    let detail = entry.detail.clone();
                    let can_retry = matches!(entry.state, State::Pending | State::Failed);
                    AnyView::new(view! {
                        column(class = "mail-org-log-entry") {
                            text(class = "mail-popover-row-title") {{title}}
                            {(!detail.is_empty()).then(|| view! {
                                text(class = "mail-org-help") {{detail}}
                            }.into_view())}
                            {can_retry.then(|| view! {
                                row(class = "mail-org-controls") {
                                    Button(
                                        size = ButtonSize::Sm,
                                        variant = ButtonVariant::Outline,
                                        disabled = Signal::derive_local(move || self.busy.get()),
                                        on:click = move |_| self.retry(mail, entry_id),
                                    ) {{text("mail-org-retry")}}
                                }
                            }.into_view())}
                        }
                    })
                })
                .collect::<Vec<_>>();
            AnyView::new(view! { column {{rows}} })
        })
    }
    fn submit(self, mail: Mailbox, target: Targets, action: impl Into<Mutation>) {
        let action = action.into();
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.dialog.set(None);
        self.notice.set(String::new());
        let account = mail.account.get_value();
        let online = !mail.offline.get_untracked();
        let folder = target.folder.clone();
        mail.tasks.run_blocking(
            "Change selected IMAP messages",
            move || {
                let batch = match action {
                    Mutation::Mail(action) => actions::queue_actions(
                        &account,
                        &target.folder,
                        target.epoch,
                        &target.uids,
                        &action,
                    )?,
                    Mutation::Training(verdict) => crate::features::transport::junk::train(
                        &account,
                        &target.folder,
                        target.epoch,
                        &target.uids,
                        verdict,
                    )?,
                };
                let flush = if online && batch.iter().any(|row| row.state == State::Pending) {
                    actions::flush_actions(&account).map(|_| ())
                } else {
                    Ok(())
                };
                Ok((
                    actions::action_list(&account)?,
                    flush,
                    batch.into_iter().map(|e| e.id).collect::<Vec<_>>(),
                ))
            },
            move |result| {
                self.busy.set(false);
                match result {
                    Ok((entries, flush, batch)) => {
                        if mail.folder.active.get_untracked() == folder {
                            self.reset();
                            mail.reload_list(online);
                        }
                        mail.folder.sync_revision.update(|v| *v += 1);
                        self.display(mail, entries, &batch);
                        if batch.is_empty() {
                            mail.status.set(text("mail-junk-learned"));
                        }
                        if let Err(e) = flush {
                            self.error(mail, e);
                            self.dialog.set(Some(Dialog::History));
                        }
                    }
                    Err(e) => self.error(mail, e),
                }
            },
        );
    }
    fn retry(self, mail: Mailbox, id: i64) {
        if self.busy.get_untracked() || mail.offline.get_untracked() {
            return;
        }
        self.busy.set(true);
        let account = mail.account.get_value();
        mail.tasks.run_blocking(
            "Retry one mailbox change",
            move || {
                actions::retry_action(&account, id)?;
                actions::action_list(&account)
            },
            move |result| {
                self.busy.set(false);
                match result {
                    Ok(entries) => {
                        self.display(mail, entries, &[id]);
                        mail.reload_list(true);
                    }
                    Err(e) => self.error(mail, e),
                }
            },
        );
    }
    fn acknowledge(self, mail: Mailbox, id: i64) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        let account = mail.account.get_value();
        mail.tasks.run_blocking(
            "Record manual review of a mailbox change",
            move || {
                actions::acknowledge_action(&account, id)?;
                actions::action_list(&account)
            },
            move |result| {
                self.busy.set(false);
                match result {
                    Ok(entries) => self.journal.set(entries),
                    Err(e) => self.error(mail, e),
                }
            },
        );
    }
    fn change_mapping(
        self,
        mail: Mailbox,
        role: Role,
        folder: Option<String>,
        targets: Option<Targets>,
    ) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        let account = mail.account.get_value();
        let value = folder.clone();
        mail.tasks.run_blocking(
            "Save special mailbox mapping",
            move || roles::set(&account, role, value.as_deref()),
            move |result| {
                self.busy.set(false);
                match result {
                    Ok(mapped) => {
                        self.mapped.set(mapped);
                        if let (Some(target), Some(folder)) = (targets, folder) {
                            self.apply_role(mail, role, folder, target);
                        } else {
                            self.show(Dialog::Manage);
                        }
                    }
                    Err(e) => self.error(mail, e),
                }
            },
        );
    }
    fn empty_trash(self, mail: Mailbox, folder: String) {
        if self.busy.get_untracked() || mail.offline.get_untracked() {
            return;
        }
        self.busy.set(true);
        let account = mail.account.get_value();
        let name = folder.clone();
        mail.tasks.run_blocking(
            "Snapshot this account's Trash UIDs",
            move || actions::trash_contents(&account, &name),
            move |result| {
                self.busy.set(false);
                match result {
                    Ok((epoch, uids)) if !uids.is_empty() => {
                        self.dialog.set(None);
                        self.removal.set(Some(Removal {
                            target: Targets {
                                folder,
                                epoch,
                                uids,
                            },
                            whole: true,
                        }));
                    }
                    Ok(_) => self.notice.set(text("mail-org-trash-empty")),
                    Err(e) => self.error(mail, e),
                }
            },
        );
    }
    fn folder_edit(self, mail: Mailbox, old: Option<String>, new: String, after: Option<Purpose>) {
        if self.busy.get_untracked() || mail.offline.get_untracked() || new.trim().is_empty() {
            return;
        }
        self.busy.set(true);
        let account = mail.account.get_value();
        let old_name = old.clone();
        let new_name = new.clone();
        let delimiter = mail.folder.available.with_untracked(|fs| {
            fs.iter()
                .find(|f| Some(&f.name) == old.as_ref())
                .and_then(|f| f.delimiter.clone())
        });
        mail.tasks.run_blocking(
            "Edit server mailbox",
            move || {
                if let Some(old) = old_name {
                    actions::rename_folder(&account, &old, &new_name)
                } else {
                    actions::create_folder(&account, &new_name)
                }
            },
            move |result| {
                self.busy.set(false);
                match result {
                    Ok(edit) => {
                        mail.folder.available.set(edit.folders);
                        let active = mail.folder.active.get_untracked();
                        if let Some(old) = old
                            && (active == old
                                || delimiter
                                    .is_some_and(|d| active.starts_with(&format!("{old}{d}"))))
                        {
                            mail.switch_folder(format!("{new}{}", &active[old.len()..]));
                        }
                        self.show(after.map_or(Dialog::Manage, Dialog::Pick));
                        match edit.mappings {
                            Ok(mapped) => self.mapped.set(mapped),
                            Err(e) => self.error(mail, e),
                        }
                    }
                    Err(e) => self.error(mail, e),
                }
            },
        );
    }
}
