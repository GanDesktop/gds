use std::sync::Arc;
use uuid::Uuid;
mod attachments;
mod editor;
mod identities;
mod outbox;
mod preflight;
mod recipients;
mod response;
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

#[derive(Default, Debug, PartialEq)]
struct Mailto {
    to: String,
    subject: String,
    body: String,
}

impl Mailto {
    fn parse(url: &url::Url) -> Option<Self> {
        fn decode(value: &str) -> Option<String> {
            percent_encoding::percent_decode_str(value)
                .decode_utf8()
                .ok()
                .map(|s| s.into_owned())
        }
        let mut fields = Self {
            to: decode(url.path())?,
            ..Self::default()
        };
        for pair in url.query().unwrap_or_default().split('&') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            match decode(key)?.to_ascii_lowercase().as_str() {
                "to" if fields.to.is_empty() => fields.to = decode(value)?,
                "subject" => fields.subject = decode(value)?,
                "body" => fields.body = decode(value)?,
                _ => {}
            }
        }
        if fields
            .to
            .chars()
            .chain(fields.subject.chars())
            .any(char::is_control)
        {
            return None;
        }
        Some(fields)
    }
}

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
    owner: zgui::reactive::StoredValue<zgui::reactive::Owner, LocalStorage>,
    account: zgui::reactive::StoredValue<transport::Account, LocalStorage>,
    pub visible: RwSignal<bool>,
    pub sending: RwSignal<bool>,
    scheduling: RwSignal<bool>,
    delivery_choice:
        zgui::reactive::StoredValue<crate::entities::outbox::schedule::Choice, LocalStorage>,
    pub(in crate::pages::mailbox) queue: outbox::QueueView,
    to: RwSignal<String, LocalStorage>,
    cc: RwSignal<String, LocalStorage>,
    bcc: RwSignal<String, LocalStorage>,
    subject: RwSignal<String, LocalStorage>,
    body: RwSignal<String, LocalStorage>,
    loading: RwSignal<bool>,
    store: RwSignal<Option<Arc<Store>>, LocalStorage>,
    pending_prefill: RwSignal<Vec<Pending>, LocalStorage>,
    identities: RwSignal<Vec<Identity>, LocalStorage>,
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

    pub fn new(status: RwSignal<String>, account: transport::Account) -> Self {
        let draft = Self {
            owner: zgui::reactive::StoredValue::new_local(
                zgui::reactive::Owner::current().expect("compose requires a workspace owner"),
            ),
            account: zgui::reactive::StoredValue::new_local(account.clone()),
            visible: RwSignal::new(false),
            sending: RwSignal::new(false),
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
            loading: RwSignal::new(true),
            store: RwSignal::new_local(None),
            pending_prefill: RwSignal::new_local(Vec::new()),
            identities: RwSignal::new_local(Vec::new()),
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
        };
        let task = Gds::current().tasks().scope().spawn_blocking_named(
            "Restore compose draft",
            move || -> Result<_> {
                let imap = account
                    .has_incoming()
                    .then(|| account.incoming_key())
                    .transpose()?;
                let smtp = account
                    .has_outgoing()
                    .then(|| account.sender_key())
                    .transpose()?;
                let (store, entries) = Store::open(&data_dir()?, imap.as_deref(), smtp.as_deref())?;
                let identities =
                    if account.sender_address().is_some() && (imap.is_some() || smtp.is_some()) {
                        crate::features::identities::book(&account).and_then(|book| book.list())
                    } else {
                        Ok(Vec::new())
                    };
                Ok((store, entries, identities))
            },
        );
        draft.with_owner(|| {
            drop(zgui::task::spawn_local(async move {
                match task
                    .await
                    .map_err(anyhow::Error::from)
                    .and_then(|result| result)
                {
                    Ok((store, entries, identities)) => {
                        match identities {
                            Ok(items) => draft.identities.set(items),
                            Err(error) => draft.disk_error(&error),
                        }
                        draft.store.set(Some(Arc::new(store)));
                        draft.entries.set(entries);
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
        draft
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
            to: self.to.get_untracked(),
            cc: self.cc.get_untracked(),
            bcc: self.bcc.get_untracked(),
            subject: self.subject.get_untracked(),
            body: self.body.get_untracked(),
            attachments: self.attachments.get_untracked(),
            thread: self.thread.get_untracked(),
            identity: self.selected_identity.get_untracked(),
        }
    }

    fn install(self, fields: Fields) {
        self.selected_identity.set(fields.identity);
        self.to.set(fields.to);
        self.cc.set(fields.cc);
        self.bcc.set(fields.bcc);
        self.subject.set(fields.subject);
        self.body.set(fields.body);
        self.attachments.set(fields.attachments);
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
        Binding::controlled(Signal::derive_local(move || field.get()), move |next| {
            if field.with_untracked(|old| old != &next) {
                field.set(next);
                self.edited();
            }
        })
    }

    fn activate(self, id: Uuid, fields: Fields) {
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
        self.managing_identities.set(false);
        self.queue.open.set(false);
        self.folder.set(true);
        self.visible.set(true);
    }
    fn prefill(self, mut fields: Fields) {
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
        let Some(mailto) = Mailto::parse(url) else {
            status.set(text("mail-invalid-mailto"));
            return;
        };
        self.prefill(Fields {
            to: mailto.to,
            subject: mailto.subject,
            body: mailto.body,
            ..Default::default()
        });
    }
    pub fn respond(self, message: &Message, response: Response) {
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
    fn send(self, mail: Mailbox, confirmed: bool) {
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
        if !account.has_outgoing() {
            mail.status.set(text("mail-config-smtp"));
            return;
        }
        let fields = self.fields();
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
                let message = Outgoing {
                    identity: fields.identity,
                    to: fields.to,
                    cc: fields.cc,
                    bcc: fields.bcc,
                    subject: fields.subject,
                    plain: fields.body,
                    html: None,
                    attachments,
                    thread: fields.thread,
                };
                let queued =
                    transport::queue_with_choice(&account, &message, Some(&source), choice)?;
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
                        match cleanup {
                            Err(error) => mail
                                .status
                                .set(format!("{} · {error}", text("mail-sent-cleanup-error"))),
                            Ok(()) if has_edits => mail.status.set(text("mail-sent-draft-kept")),
                            Ok(()) => mail.status.set(text("mail-sent")),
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

#[cfg(test)]
mod tests {
    use super::Mailto;
    use url::Url;

    #[test]
    fn mailto_prefills_literal_plus_utf8_and_multiline_body() {
        let link = Url::parse("mailto:reader+demo@example.org?subject=%E9%82%AE%E4%BB%B6+A&body=first%0D%0Asecond&bcc=ignored@example.org").unwrap();
        assert_eq!(
            Mailto::parse(&link),
            Some(Mailto {
                to: "reader+demo@example.org".into(),
                subject: "邮件+A".into(),
                body: "first\r\nsecond".into(),
            })
        );
        assert!(
            Mailto::parse(&Url::parse("mailto:x@example.org?subject=A%0AB").unwrap()).is_none()
        );
    }
}
