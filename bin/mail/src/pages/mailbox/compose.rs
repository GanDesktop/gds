use std::sync::Arc;
use uuid::Uuid;
mod attachments;
mod cloud;
mod editor;
mod identities;
mod outbox;
mod preflight;
mod protection;
mod recipients;
mod replica;
mod response;
mod rich;
mod schedule;
mod snippets;
mod spelling;
mod view;

use anyhow::Result;
use gds::{app::Gds, i18n::text_untracked as text};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

use super::Mailbox;
use crate::{
    entities::{
        attachment::{Attachment, ThreadHeaders},
        identity::Identity,
        message::Message,
    },
    features::{
        draft::{Entry, Fields, Store},
        transport::{self, Outgoing},
    },
    shared::data::data_dir,
};

use crate::entities::mailto::Mailto;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Response {
    Reply,
    ReplyAll,
    Forward,
    ForwardAsAttachment,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Confirm {
    Send,
    Discard,
}

#[derive(Clone)]
enum Pending {
    Prefill(Fields),
    Response(Arc<[u8]>, Response),
    New,
}

#[derive(Clone, Copy)]
pub(super) struct Draft {
    protection: RwSignal<crate::entities::protection::Protection>,
    server: replica::Panel,
    cloud: cloud::Panel,
    clouds: RwSignal<Vec<crate::entities::cloud::Reference>, LocalStorage>,
    owner: zgui::reactive::StoredValue<zgui::reactive::Owner, LocalStorage>,
    account: zgui::reactive::StoredValue<transport::Account, LocalStorage>,
    pub visible: RwSignal<bool>,
    pub sending: RwSignal<bool>,
    send_notice: RwSignal<Option<&'static str>>,
    scheduling: RwSignal<bool>,
    delivery_choice:
        zgui::reactive::StoredValue<crate::entities::outbox::schedule::Choice, LocalStorage>,
    pub(in crate::pages::mailbox) queue: outbox::QueueView,
    to: RwSignal<String, LocalStorage>,
    cc: RwSignal<String, LocalStorage>,
    bcc: RwSignal<String, LocalStorage>,
    subject: RwSignal<String, LocalStorage>,
    body: RwSignal<String, LocalStorage>,
    format: RwSignal<crate::entities::rich_body::Format, LocalStorage>,
    restore_started: zgui::reactive::StoredValue<bool, LocalStorage>,
    loading: RwSignal<bool>,
    store: RwSignal<Option<Arc<Store>>, LocalStorage>,
    pending_prefill: RwSignal<Vec<Pending>, LocalStorage>,
    identities: RwSignal<Vec<Identity>, LocalStorage>,
    sender_hint: RwSignal<Option<String>, LocalStorage>,
    selected_identity: RwSignal<Option<Identity>, LocalStorage>,
    managing_identities: RwSignal<bool>,
    entries: RwSignal<Vec<Entry>, LocalStorage>,
    active: RwSignal<Uuid>,
    folder: RwSignal<bool>,
    attachments: RwSignal<Vec<Attachment>, LocalStorage>,
    thread: RwSignal<ThreadHeaders, LocalStorage>,
    confirm: RwSignal<Option<Confirm>>,
    importing: RwSignal<Option<Uuid>>,
    progress: RwSignal<String>,
    status: RwSignal<String>,
    revision: RwSignal<u64>,
    error: RwSignal<Option<String>>,
}

impl Draft {
    pub(super) fn in_folder(self) -> bool {
        self.visible.get()
            && (self.folder.get() || self.queue.open.get())
            && !self.managing_identities.get()
    }

    pub fn new(
        status: RwSignal<String>,
        account: transport::Account,
        offline: RwSignal<bool>,
    ) -> Self {
        Self {
            protection: RwSignal::new(Default::default()),
            server: replica::Panel::new(offline),
            cloud: cloud::Panel::new(),
            clouds: RwSignal::new_local(vec![]),
            owner: zgui::reactive::StoredValue::new_local(
                zgui::reactive::Owner::current().expect("compose requires a workspace owner"),
            ),
            account: zgui::reactive::StoredValue::new_local(account.clone()),
            visible: RwSignal::new(false),
            sending: RwSignal::new(false),
            send_notice: RwSignal::new(None),
            scheduling: RwSignal::new(false),
            delivery_choice: zgui::reactive::StoredValue::new_local(
                crate::entities::outbox::schedule::Choice::Now,
            ),
            queue: outbox::QueueView::new(),
            to: RwSignal::new_local(String::new()),
            cc: RwSignal::new_local(String::new()),
            bcc: RwSignal::new_local(String::new()),
            subject: RwSignal::new_local(String::new()),
            body: RwSignal::new_local(String::new()),
            format: RwSignal::new_local(Default::default()),
            restore_started: zgui::reactive::StoredValue::new_local(false),
            loading: RwSignal::new(true),
            store: RwSignal::new_local(None),
            pending_prefill: RwSignal::new_local(Vec::new()),
            identities: RwSignal::new_local(Vec::new()),
            sender_hint: RwSignal::new_local(None),
            selected_identity: RwSignal::new_local(None),
            managing_identities: RwSignal::new(false),
            entries: RwSignal::new_local(Vec::new()),
            active: RwSignal::new(Uuid::new_v4()),
            folder: RwSignal::new(false),
            attachments: RwSignal::new_local(Vec::new()),
            thread: RwSignal::new_local(ThreadHeaders::default()),
            confirm: RwSignal::new(None),
            importing: RwSignal::new(None),
            progress: RwSignal::new(String::new()),
            status,
            revision: RwSignal::new(0),
            error: RwSignal::new(None),
        }
    }

    pub(super) fn restore(self) {
        if self.restore_started.get_value() {
            return;
        }
        self.restore_started.set_value(true);
        self.with_owner(|| self.load());
    }

    fn load(self) {
        let draft = self;
        let account = self.account.get_value();
        let scope = Gds::current().tasks().owner_scope("Mail composer");
        let task = scope.spawn_blocking_named("Restore compose draft", move || -> Result<_> {
            let (store, entries) = Store::for_account(&data_dir()?, &account)?;
            let identities = if account.sender_address().is_some()
                && (account.has_incoming() || account.has_outgoing())
            {
                crate::features::identities::book(&account).and_then(|book| book.list())
            } else {
                Ok(Vec::new())
            };
            let (_, conflicts) = store.server_entries()?;
            let managed = store.has_server_state()?;
            Ok((store, entries, identities, conflicts, managed))
        });
        let checkpoints =
            zgui::reactive::use_context::<crate::features::draft::checkpoints::Checkpoints>();
        draft.with_owner(|| {
            drop(zgui::task::spawn_local(async move {
                match task
                    .await
                    .map_err(anyhow::Error::from)
                    .and_then(|result| result)
                {
                    Ok((store, entries, identities, conflicts, managed)) => {
                        match identities {
                            Ok(items) => draft.identities.set(items),
                            Err(error) => draft.disk_error(&error),
                        }
                        let store = Arc::new(store);
                        if let Some(checkpoints) = &checkpoints {
                            checkpoints.register(&store);
                        }
                        draft.store.set(Some(store));
                        draft.entries.set(entries);
                        draft.server.conflicts.set(conflicts);
                        draft.server.managed.set(managed);
                        draft.remove_sources(&draft.queue.accepted_sources());
                    }
                    Err(error) => draft.disk_error(&error),
                }
                draft.loading.set(false);
                let queued = std::mem::take(&mut *draft.pending_prefill.write_untracked());
                for pending in queued {
                    match pending {
                        Pending::New => draft.new_message(),
                        Pending::Prefill(fields) => draft.prefill(fields),
                        Pending::Response(raw, mode) => match Message::parse(&raw) {
                            Ok(message) => draft.respond(&message, mode),
                            Err(error) => draft.status.set(error.to_string()),
                        },
                    }
                }
            }));
        });
        draft.watch_server();
    }

    fn with_owner(self, f: impl FnOnce()) {
        self.owner.with_value(|owner| owner.with(f));
    }

    fn disk_error(self, error: &anyhow::Error) {
        self.error.set(Some(format!(
            "{} · {error}",
            text("mail-draft-storage-error")
        )));
    }

    fn fields(self) -> Fields {
        Fields {
            sender_hint: self.sender_hint.get_untracked(),
            to: self.to.get_untracked(),
            cc: self.cc.get_untracked(),
            bcc: self.bcc.get_untracked(),
            subject: self.subject.get_untracked(),
            body: self.body.get_untracked(),
            format: self.format.get_untracked(),
            attachments: self.attachments.get_untracked(),
            protection: self.protection.get_untracked(),
            clouds: self.clouds.get_untracked(),
            thread: self.thread.get_untracked(),
            identity: self.selected_identity.get_untracked(),
        }
    }

    fn install(self, fields: Fields) {
        self.sender_hint.set(fields.sender_hint);
        self.selected_identity.set(fields.identity);
        self.to.set(fields.to);
        self.cc.set(fields.cc);
        self.bcc.set(fields.bcc);
        self.subject.set(fields.subject);
        self.body.set(fields.body);
        self.format.set(fields.format);
        self.attachments.set(fields.attachments);
        self.protection.set(fields.protection);
        self.clouds.set(fields.clouds);
        self.thread.set(fields.thread);
    }

    fn edited(self) {
        self.confirm.set(None);
        self.revision.update(|r| *r += 1);
        let entry = Entry {
            id: self.active.get_untracked(),
            revision: self.revision.get_untracked(),
            fields: self.fields(),
        };
        self.remember(&entry);
        self.persist(entry);
        self.defer_server_sync();
    }

    fn remember(self, entry: &Entry) {
        self.entries.update(|entries| {
            if let Some(index) = entries.iter().position(|e| e.id == entry.id) {
                if entry.fields.is_empty() {
                    entries.remove(index);
                } else {
                    entries[index] = entry.clone();
                }
            } else if !entry.fields.is_empty() {
                entries.insert(0, entry.clone());
            }
        });
    }

    fn persist(self, entry: Entry) {
        let Some(store) = self.store.get_untracked() else {
            return;
        };
        if store.queue(entry) {
            let task = Gds::current()
                .tasks()
                .scope()
                .spawn_blocking_named("Save compose draft", move || store.drain());
            self.with_owner(|| {
                drop(zgui::task::spawn_local(async move {
                    match task
                        .await
                        .map_err(anyhow::Error::from)
                        .and_then(|result| result)
                    {
                        Ok(()) => self.error.set(None),
                        Err(error) => self.disk_error(&error),
                    }
                }));
            });
        }
    }

    fn binding(self, field: RwSignal<String, LocalStorage>) -> Binding<String> {
        Binding::controlled(
            Signal::derive_local(move || field.get()),
            move |next: String| {
                if field.with_untracked(|old| old != &next) {
                    if field == self.body && !self.format.with_untracked(|format| format.is_empty())
                    {
                        field.with_untracked(|old| self.format.update(|f| f.changed(old, &next)));
                        self.prune_images();
                    }
                    field.set(next);
                    self.edited();
                }
            },
        )
    }

    fn activate(self, id: Uuid, fields: Fields) {
        if let Some(store) = self.store.get_untracked() {
            store.protect_server_editor(Some(id));
        }
        self.queue.open.set(false);
        self.managing_identities.set(false);
        self.active.set(id);
        self.scheduling.set(false);
        self.confirm.set(None);
        self.install(fields);
        self.folder.set(false);
        self.visible.set(true);
    }
    pub fn new_message(self) {
        self.restore();
        if self.loading.get_untracked() {
            self.pending_prefill.update(|q| q.push(Pending::New));
            return;
        }
        self.activate(
            Uuid::new_v4(),
            Fields {
                identity: self.identities.with_untracked(|i| i.first().cloned()),
                ..Default::default()
            },
        );
    }
    pub fn open_folder(self) {
        self.restore();
        if let Some(store) = self.store.get_untracked() {
            store.protect_server_editor(None);
        }
        self.server.managed.set(true);
        self.managing_identities.set(false);
        self.queue.open.set(false);
        self.folder.set(true);
        self.visible.set(true);
        self.server_sync();
    }
    fn prefill(self, mut fields: Fields) {
        self.restore();
        if self.loading.get_untracked() {
            self.pending_prefill
                .update(|q| q.push(Pending::Prefill(fields)));
            return;
        }
        if fields.identity.is_none() {
            fields.identity = self.identities.with_untracked(|i| i.first().cloned());
        }
        self.activate(Uuid::new_v4(), fields);
        self.edited();
    }
    pub fn mailto(self, url: &url::Url, status: RwSignal<String>) {
        let Ok(mailto) = Mailto::parse(url) else {
            status.set(text("mail-invalid-mailto"));
            return;
        };
        self.open_mailto(mailto);
    }
    pub(super) fn open_mailto(self, mailto: Mailto) {
        self.prefill(Fields {
            to: mailto.to,
            cc: mailto.cc,
            bcc: mailto.bcc,
            subject: mailto.subject,
            body: mailto.body,
            ..Default::default()
        });
    }
    pub fn respond(self, message: &Message, response: Response) {
        self.restore();
        if self.loading.get_untracked() {
            self.pending_prefill
                .update(|q| q.push(Pending::Response(message.raw.clone(), response)));
            return;
        }
        let mut own = self.account.with_value(|account| account.addresses());
        let identities = self.identities.get_untracked();
        own.extend(identities.iter().map(|i| i.from.clone()));
        match response::create(
            message,
            response,
            &own,
            &text("mail-compose-wrote"),
            &text("mail-compose-forwarded"),
        ) {
            Ok(mut fields) => {
                if matches!(response, Response::Reply | Response::ReplyAll) {
                    fields.identity =
                        crate::entities::identity::for_reply(&message.raw, &identities);
                }
                self.prefill(fields);
            }
            Err(error) => self.status.set(error.to_string()),
        }
    }
    fn discard(self) {
        self.install(Fields::default());
        self.edited();
        self.open_folder();
    }
    fn warning(self) -> Option<String> {
        let hints = preflight::warnings(&self.fields());
        (!hints.is_empty()).then(|| hints.into_iter().map(text).collect::<Vec<_>>().join(" "))
    }
    pub(super) fn is_editor(self) -> bool {
        self.visible.get_untracked()
            && !self.managing_identities.get_untracked()
            && !self.queue.open.get_untracked()
            && !self.folder.get_untracked()
    }

    pub(super) fn editor_commands_enabled(self) -> bool {
        self.confirm.with_untracked(Option::is_none)
            && !self.scheduling.get_untracked()
            && !self.sending.get_untracked()
            && !self.loading.get_untracked()
            && self.importing.with_untracked(Option::is_none)
    }

    pub(super) fn send(self, mail: Mailbox, confirmed: bool) {
        if !confirmed {
            self.delivery_choice
                .set_value(crate::entities::outbox::schedule::Choice::Now);
        }
        self.send_choice(mail, confirmed);
    }
    fn send_choice(self, mail: Mailbox, confirmed: bool) {
        if self.loading.get_untracked()
            || self.sending.get_untracked()
            || self.importing.get_untracked() == Some(self.active.get_untracked())
        {
            return;
        }
        let account = mail.account.get_value();
        let offline = mail.offline.get_untracked();
        if let Some(reason) = self.send_notice.get_untracked() {
            mail.status.set(text(reason));
            return;
        }
        if !account.has_outgoing() {
            mail.status.set(text("mail-config-smtp"));
            return;
        }
        let fields = self.fields();
        let Ok(sender) = fields.delivery_identity(
            &self.identities.get_untracked(),
            account.sender_address().as_deref(),
        ) else {
            mail.status.set(text("mail-server-draft-sender"));
            return;
        };
        if let Some(key) = preflight::missing_required(&fields) {
            mail.status.set(text(key));
            return;
        }
        if (!confirmed || self.confirm.get_untracked() != Some(Confirm::Send))
            && self.warning().is_some()
        {
            self.confirm.set(Some(Confirm::Send));
            return;
        }
        self.confirm.set(None);
        let Some(store) = self.store.get_untracked() else {
            mail.status.set(text("mail-draft-storage-error"));
            return;
        };
        let id = self.active.get_untracked();
        self.sending.set(true);
        mail.status.set(text("mail-sending"));
        let choice = self.delivery_choice.get_value();
        let held = !matches!(choice, crate::entities::outbox::schedule::Choice::Now);
        let revision = self.revision.get_untracked();
        let entry = Entry {
            id,
            revision,
            fields,
        };
        mail.run_blocking(
            "Submit mail via SMTP",
            move || {
                store.save(&entry)?;
                let attachments = store.attachments(&entry)?;
                let source = Store::source(id, &entry.fields)?;
                let fields = entry.fields;
                let clouds = transport::cloud::seal(&account, id, &fields.clouds)?;
                let (plain, html) = fields.alternatives();
                let message = Outgoing {
                    protection: fields.protection,
                    identity: sender,
                    to: fields.to,
                    cc: fields.cc,
                    bcc: fields.bcc,
                    subject: fields.subject,
                    plain,
                    html,
                    attachments,
                    thread: fields.thread,
                };
                let queued = transport::queue_clouds_with_choice(
                    &account,
                    &message,
                    Some(&source),
                    choice,
                    clouds,
                )?;
                let item = if offline || held {
                    queued
                } else {
                    transport::submit_queued(&account, queued.id)?
                };
                // Persist the acknowledgement here even if the window has already closed.
                Ok((
                    if item.delivery == "accepted" {
                        store.sent(id, revision)
                    } else {
                        Ok(())
                    },
                    item,
                ))
            },
            move |result| {
                self.sending.set(false);
                match result {
                    Ok((cleanup, item)) => {
                        if let Some(plan) = &item.schedule {
                            self.queue.wake.update(|v| *v = (*v).min(plan.due));
                        }
                        if item.delivery != "accepted" {
                            let state = outbox::describe(&item);
                            mail.status.set(if item.detail.is_empty() {
                                state
                            } else {
                                format!("{state} · {}", item.detail)
                            });
                            if self.visible.get_untracked()
                                && self.active.get_untracked() == id
                                && matches!(
                                    item.delivery.as_str(),
                                    "queued" | "partial" | "unknown" | "scheduled" | "grace"
                                )
                            {
                                self.queue.show_item(mail, Some(item.id));
                            }
                            return;
                        }
                        let has_edits = self.entries.with_untracked(|items| {
                            items.iter().any(|e| e.id == id && e.revision > revision)
                        });
                        if !has_edits && cleanup.is_ok() {
                            if let Some(store) = self.store.get_untracked() {
                                let cleanup = Gds::current().tasks().scope().spawn_blocking_named(
                                    "Release sent attachment snapshots",
                                    move || store.release_sent(id),
                                );
                                self.with_owner(|| {
                                    drop(zgui::task::spawn_local(async move {
                                        let _ = cleanup.await;
                                    }))
                                });
                            }
                            self.entries.update(|items| items.retain(|e| e.id != id));
                            if self.active.get_untracked() == id {
                                self.install(Fields::default());
                                if self.visible.get_untracked() {
                                    self.open_folder();
                                }
                            }
                        }
                        self.defer_server_sync();
                        match cleanup {
                            Err(error) => mail
                                .status
                                .set(format!("{} · {error}", text("mail-sent-cleanup-error"))),
                            Ok(()) if has_edits => mail.status.set(text("mail-sent-draft-kept")),
                            Ok(()) => {
                                mail.status
                                    .set(text(if mail.account.get_value().ews().is_some() {
                                        "mail-ews-sent"
                                    } else if mail.account.get_value().graph().is_some() {
                                        "mail-graph-sent"
                                    } else if mail.account.get_value().jmap().is_some() {
                                        "mail-account-jmap-sent"
                                    } else {
                                        "mail-sent"
                                    }))
                            }
                        }
                    }
                    Err(error) => mail.status.set(error.to_string()),
                }
            },
        );
    }

    fn remove_sources(self, sources: &[String]) {
        if sources.is_empty() {
            return;
        }
        self.defer_server_sync();
        let removed_current = self.entries.with_untracked(|entries| {
            entries
                .iter()
                .find(|e| e.id == self.active.get_untracked())
                .is_some_and(|e| Store::source(e.id, &e.fields).is_ok_and(|s| sources.contains(&s)))
        });
        self.entries.update(|entries| {
            entries.retain(|e| !Store::source(e.id, &e.fields).is_ok_and(|s| sources.contains(&s)))
        });
        if removed_current {
            self.install(Fields::default());
            if self.visible.get_untracked() && !self.queue.open.get_untracked() {
                self.open_folder();
            }
        }
    }
}
