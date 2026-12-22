use std::sync::Arc;
use uuid::Uuid;
mod attachments;
mod cloud;
mod editor;
mod form;
mod identities;
mod local;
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

use super::{Mailbox, tasks::WindowTasks};
use crate::{
    entities::{identity::Identity, message::Message},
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

#[derive(Clone)]
pub(super) struct ReferenceMessage {
    pub sender: String,
    pub recipients: String,
    pub sent_at: Option<std::time::SystemTime>,
    pub subject: String,
    pub body: String,
}

#[derive(Clone, Copy)]
pub(super) struct Draft {
    form: form::Form,
    pub(super) reference: RwSignal<Option<ReferenceMessage>, LocalStorage>,
    pub(super) show_reference: RwSignal<bool>,
    local: local::DraftBook,
    pending_prefill: RwSignal<Vec<Pending>, LocalStorage>,
    restore_started: zgui::reactive::StoredValue<bool, LocalStorage>,
    loading: RwSignal<bool>,
    tasks: WindowTasks,
    server: replica::Panel,
    cloud: cloud::Panel,
    account: zgui::reactive::StoredValue<transport::Account, LocalStorage>,
    pub visible: RwSignal<bool>,
    pub sending: RwSignal<bool>,
    send_notice: RwSignal<Option<&'static str>>,
    scheduling: RwSignal<bool>,
    delivery_choice:
        zgui::reactive::StoredValue<crate::entities::outbox::schedule::Choice, LocalStorage>,
    pub(in crate::pages::mailbox) queue: outbox::QueueView,
    identities: RwSignal<Vec<Identity>, LocalStorage>,
    managing_identities: RwSignal<bool>,
    folder: RwSignal<bool>,
    confirm: RwSignal<Option<Confirm>>,
    importing: RwSignal<Option<Uuid>>,
    progress: RwSignal<String>,
    status: RwSignal<String>,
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
        tasks: WindowTasks,
    ) -> Self {
        Self {
            form: form::Form::new(),
            reference: RwSignal::new_local(None),
            show_reference: RwSignal::new(false),
            pending_prefill: RwSignal::new_local(Vec::new()),
            restore_started: zgui::reactive::StoredValue::new_local(false),
            loading: RwSignal::new(true),
            local: local::DraftBook::new(),
            tasks,
            server: replica::Panel::new(offline),
            cloud: cloud::Panel::new(),
            account: zgui::reactive::StoredValue::new_local(account.clone()),
            visible: RwSignal::new(false),
            sending: RwSignal::new(false),
            send_notice: RwSignal::new(None),
            scheduling: RwSignal::new(false),
            delivery_choice: zgui::reactive::StoredValue::new_local(
                crate::entities::outbox::schedule::Choice::Now,
            ),
            queue: outbox::QueueView::new(),
            identities: RwSignal::new_local(Vec::new()),
            managing_identities: RwSignal::new(false),
            folder: RwSignal::new(false),
            confirm: RwSignal::new(None),
            importing: RwSignal::new(None),
            progress: RwSignal::new(String::new()),
            status,
        }
    }

    pub(super) fn restore(self) {
        if self.restore_started.get_value() {
            return;
        }
        self.restore_started.set_value(true);
        self.tasks.with_owner(|| self.load());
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
        draft.tasks.with_owner(|| {
            drop(zgui::task::spawn_local(async move {
                match task
                    .await
                    .map_err(anyhow::Error::from)
                    .and_then(|result| result)
                {
                    Ok((store, entries, identities, conflicts, managed)) => {
                        match identities {
                            Ok(items) => draft.identities.set(items),
                            Err(error) => draft.local.disk_error(&error),
                        }
                        let store = Arc::new(store);
                        if let Some(checkpoints) = &checkpoints {
                            checkpoints.register(&store);
                        }
                        draft.local.store.set(Some(store));
                        draft.local.entries.set(entries);
                        draft.server.conflicts.set(conflicts);
                        draft.server.managed.set(managed);
                        draft.remove_sources(&draft.queue.accepted_sources());
                    }
                    Err(error) => draft.local.disk_error(&error),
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

    fn edited(self) {
        self.confirm.set(None);
        self.local.save(
            self.local.active.get_untracked(),
            self.form.snapshot(),
            self.tasks,
        );
        self.defer_server_sync();
    }

    fn binding(self, field: RwSignal<String, LocalStorage>) -> Binding<String> {
        Binding::controlled(
            Signal::derive_local(move || field.get()),
            move |next: String| {
                if field.with_untracked(|old| old != &next) {
                    if field == self.form.body
                        && !self.form.format.with_untracked(|format| format.is_empty())
                    {
                        field.with_untracked(|old| {
                            self.form.format.update(|f| f.changed(old, &next))
                        });
                        self.prune_images();
                    }
                    field.set(next);
                    self.edited();
                }
            },
        )
    }

    fn activate(self, id: Uuid, fields: Fields) {
        if let Some(store) = self.local.store.get_untracked() {
            store.protect_server_editor(Some(id));
        }
        self.queue.open.set(false);
        self.managing_identities.set(false);
        self.local.active.set(id);
        self.scheduling.set(false);
        self.confirm.set(None);
        self.form.install(fields);
        self.folder.set(false);
        self.visible.set(true);
    }
    pub fn new_message(self) {
        self.restore();
        if self.loading.get_untracked() {
            self.pending_prefill.update(|q| q.push(Pending::New));
            return;
        }
        self.reference.set(None);
        self.show_reference.set(false);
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
        if let Some(store) = self.local.store.get_untracked() {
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
                let body = if !message.text.trim().is_empty() {
                    message.text.clone()
                } else {
                    message.html.as_ref().map(|h| h.plain()).unwrap_or_default()
                };
                self.reference.set(Some(ReferenceMessage {
                    sender: if message.from.is_empty() {
                        message.sender_label.clone()
                    } else {
                        message.from.clone()
                    },
                    recipients: message.to.clone(),
                    sent_at: message.sent_at,
                    subject: super::subject(message),
                    body,
                }));
                self.show_reference.set(true);
                self.prefill(fields);
            }
            Err(error) => self.status.set(error.to_string()),
        }
    }
    fn discard(self) {
        self.form.install(Fields::default());
        self.edited();
        self.open_folder();
    }
    fn warning(self) -> Option<String> {
        let hints = preflight::warnings(&self.form.snapshot());
        (!hints.is_empty()).then(|| hints.into_iter().map(text).collect::<Vec<_>>().join(" "))
    }
    pub(super) fn is_editor(self) -> bool {
        self.visible.get_untracked()
            && !self.managing_identities.get_untracked()
            && !self.queue.open.get_untracked()
            && !self.folder.get_untracked()
    }

    pub(super) fn is_editor_reactive(self) -> bool {
        self.visible.get()
            && !self.managing_identities.get()
            && !self.queue.open.get()
            && !self.folder.get()
    }

    pub(super) fn has_reference(self) -> bool {
        self.reference.with(Option::is_some)
    }

    pub(super) fn compose_heading(self) -> String {
        let subj = self.form.subject.get();
        let prefix = if self.form.thread.with(|t| t.in_reply_to.is_some()) {
            text("mail-reply")
        } else {
            text("mail-compose-new-message")
        };
        if subj.trim().is_empty() {
            prefix
        } else {
            format!("{prefix} · {}", subj.trim())
        }
    }

    pub(super) fn save_badge(self) -> Option<String> {
        if self.local.error.with(Option::is_some) {
            return Some(text("mail-draft-storage-error"));
        }
        let empty = self.form.to.with(|s| s.trim().is_empty())
            && self.form.cc.with(|s| s.trim().is_empty())
            && self.form.bcc.with(|s| s.trim().is_empty())
            && self.form.subject.with(|s| s.trim().is_empty())
            && self.form.body.with(|s| s.trim().is_empty())
            && self.form.attachments.with(Vec::is_empty);
        if empty && self.local.revision.get() == 0 {
            None
        } else {
            Some(text("mail-compose-autosaved"))
        }
    }

    pub(super) fn footer_status(self) -> String {
        let chars = self.form.body.with(|b| b.chars().count()) as i64;
        let files_bytes: u64 = self
            .form
            .attachments
            .with(|items| items.iter().map(|a| a.size).sum());
        let mut parts = vec![gds::t_untracked!("mail-compose-word-count", count = chars)];
        if files_bytes > 0 {
            parts.push(format!(
                "{} {}",
                text("mail-print-attachments"),
                super::document::format_bytes(files_bytes)
            ));
        }
        if let Some(error) = self.local.error.get() {
            parts.push(error);
        }
        parts.join(" · ")
    }

    pub(super) fn pop_out(self, mail: Mailbox) {
        let Some(windows) = try_use_windows() else {
            return;
        };
        let draft_id = self.local.active.get_untracked();
        let draft_rev = self.local.revision.get_untracked();
        let fields = self.form.snapshot();
        let account = self.account.get_value();
        let offline = mail.offline;
        let title = if fields.subject.trim().is_empty() {
            text("mail-compose-new-message")
        } else {
            format!("{} — {}", text("mail-compose"), fields.subject.trim())
        };
        self.edited();
        mail.show_inbox();
        let size = gds::ui::window::fit_size(zgui::geom::Size::new(
            zgui::geom::CssPx(880.0),
            zgui::geom::CssPx(720.0),
        ));
        windows.open(
            gds::ui::window::workspace_options(title, None)
                .with_size(size.width.0, size.height.0),
            move || {
                let _ = Gds::current().appearance().install_window_sheet();
                super::styles::install();
                let status = RwSignal::new(String::new());
                let tasks = WindowTasks::new("Pop-out compose window");
                let standalone = Draft::new(status, account.clone(), offline, tasks);
                standalone.local.active.set(draft_id);
                standalone.local.revision.set(draft_rev);
                standalone.form.install(fields.clone());
                standalone.visible.set(true);
                standalone.restore();
                AnyView::new(view! {
                    gds::ui::keytips::KeytipHost {
                        gds::ui::notifications::NotificationHost {
                            gds::ui::Frame(without_sidebar = true) {
                                column(
                                    class = "mail-window",
                                    on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                                        if ev.modifiers.control()
                                            && ev.key == zgui::vocab::Key::Named(zgui::vocab::NamedKey::Enter)
                                            && standalone.editor_commands_enabled()
                                        {
                                            ev.prevent_default();
                                            ev.stop_propagation();
                                            standalone.send(mail, false);
                                        }
                                    },
                                ) {
                                    gds::ui::FrameToolbar(controls = AnyView::new(view! {
                                        row(class = "mail-toolbar") {
                                            text(class = "mail-toolbar-compose-title") {{move || standalone.compose_heading()}}
                                            {move || standalone.save_badge().map(|badge| view! {
                                                gds::ui::Tag(pill = true, size = gds::ui::TagSize::Sm, outline = true) {{badge}}
                                            }.into_view())}
                                            gds::ui::WindowDragArea(class = "mail-toolbar-space") {}
                                        }
                                    }))
                                    gds::ui::FrameWorkspace(paint_content_surface = true) {
                                        {standalone.view(mail)}
                                    }
                                    gds::ui::FrameFooter(
                                        sidebar_status = AnyView::new(()),
                                        status = AnyView::new(view! {
                                            text(class = "mail-footer-status") {{move || {
                                                let s = status.get();
                                                if s.is_empty() { standalone.footer_status() } else { s }
                                            }}}
                                        }),
                                        controls = AnyView::new(()),
                                    )
                                }
                            }
                        }
                    }
                })
            },
        );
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
            || self.importing.get_untracked() == Some(self.local.active.get_untracked())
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
        let fields = self.form.snapshot();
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
        let Some(store) = self.local.store.get_untracked() else {
            mail.status.set(text("mail-draft-storage-error"));
            return;
        };
        let id = self.local.active.get_untracked();
        self.sending.set(true);
        mail.status.set(text("mail-sending"));
        let choice = self.delivery_choice.get_value();
        let held = !matches!(choice, crate::entities::outbox::schedule::Choice::Now);
        let revision = self.local.revision.get_untracked();
        let entry = Entry {
            id,
            revision,
            fields,
        };
        mail.tasks.run_blocking(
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
                                && self.local.active.get_untracked() == id
                                && matches!(
                                    item.delivery.as_str(),
                                    "queued" | "partial" | "unknown" | "scheduled" | "grace"
                                )
                            {
                                self.queue.show_item(mail, Some(item.id));
                            }
                            return;
                        }
                        let has_edits = self.local.entries.with_untracked(|items| {
                            items.iter().any(|e| e.id == id && e.revision > revision)
                        });
                        if !has_edits && cleanup.is_ok() {
                            if let Some(store) = self.local.store.get_untracked() {
                                let cleanup = Gds::current().tasks().scope().spawn_blocking_named(
                                    "Release sent attachment snapshots",
                                    move || store.release_sent(id),
                                );
                                self.tasks.with_owner(|| {
                                    drop(zgui::task::spawn_local(async move {
                                        let _ = cleanup.await;
                                    }))
                                });
                            }
                            self.local
                                .entries
                                .update(|items| items.retain(|e| e.id != id));
                            if self.local.active.get_untracked() == id {
                                self.form.install(Fields::default());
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
        let removed_current = self.local.entries.with_untracked(|entries| {
            entries
                .iter()
                .find(|e| e.id == self.local.active.get_untracked())
                .is_some_and(|e| Store::source(e.id, &e.fields).is_ok_and(|s| sources.contains(&s)))
        });
        self.local.entries.update(|entries| {
            entries.retain(|e| !Store::source(e.id, &e.fields).is_ok_and(|s| sources.contains(&s)))
        });
        if removed_current {
            self.form.install(Fields::default());
            if self.visible.get_untracked() && !self.queue.open.get_untracked() {
                self.open_folder();
            }
        }
    }
}
