use std::sync::Arc;

use anyhow::Result;
use gds::{
    app::Gds,
    i18n::text_untracked as text,
    ui::{
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::{InputFieldProps, TextareaFieldProps},
    },
};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

use super::Mailbox;
use crate::{
    features::{
        draft::{Fields, Store},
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

#[derive(Clone, Copy)]
pub(super) struct Draft {
    pub visible: RwSignal<bool>,
    pub sending: RwSignal<bool>,
    to: RwSignal<String, LocalStorage>,
    cc: RwSignal<String, LocalStorage>,
    bcc: RwSignal<String, LocalStorage>,
    subject: RwSignal<String, LocalStorage>,
    body: RwSignal<String, LocalStorage>,
    loading: RwSignal<bool>,
    store: RwSignal<Option<Arc<Store>>, LocalStorage>,
    pending_prefill: RwSignal<Option<Fields>, LocalStorage>,
    revision: RwSignal<u64>,
    error: RwSignal<Option<String>>,
}

impl Draft {
    pub fn new(status: RwSignal<String>) -> Self {
        let draft = Self {
            visible: RwSignal::new(false),
            sending: RwSignal::new(false),
            to: RwSignal::new_local(String::new()),
            cc: RwSignal::new_local(String::new()),
            bcc: RwSignal::new_local(String::new()),
            subject: RwSignal::new_local(String::new()),
            body: RwSignal::new_local(String::new()),
            loading: RwSignal::new(true),
            store: RwSignal::new_local(None),
            pending_prefill: RwSignal::new_local(None),
            revision: RwSignal::new(0),
            error: RwSignal::new(None),
        };
        let task = Gds::current().tasks().scope().spawn_blocking_named(
            "Restore compose draft",
            || -> Result<_> {
                let imap = transport::incoming_configured()
                    .then(transport::configured_account_key)
                    .transpose()?;
                let smtp = transport::outgoing_configured()
                    .then(transport::configured_sender_key)
                    .transpose()?;
                Store::open(&data_dir()?, imap.as_deref(), smtp.as_deref())
            },
        );
        Gds::current().with(|| {
            drop(zgui::task::spawn_local(async move {
                match task
                    .await
                    .map_err(anyhow::Error::from)
                    .and_then(|result| result)
                {
                    Ok((store, fields)) => {
                        draft.store.set(Some(Arc::new(store)));
                        draft.install(fields);
                    }
                    Err(error) => draft.disk_error(&error),
                }
                draft.loading.set(false);
                if let Some(fields) = draft.pending_prefill.get_untracked() {
                    draft.pending_prefill.set(None);
                    if !draft.prefill(fields) {
                        status.set(text("mail-existing-draft"));
                    }
                }
            }));
        });
        draft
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
        }
    }

    fn install(self, fields: Fields) {
        self.to.set(fields.to);
        self.cc.set(fields.cc);
        self.bcc.set(fields.bcc);
        self.subject.set(fields.subject);
        self.body.set(fields.body);
    }

    fn edited(self) {
        self.revision.update(|r| *r += 1);
        let Some(store) = self.store.get_untracked() else {
            return;
        };
        if store.queue(self.revision.get_untracked(), self.fields()) {
            let task = Gds::current()
                .tasks()
                .scope()
                .spawn_blocking_named("Save compose draft", move || store.drain());
            Gds::current().with(|| {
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

    fn prefill(self, fields: Fields) -> bool {
        if self.loading.get_untracked() && self.pending_prefill.with_untracked(Option::is_none) {
            self.pending_prefill.set(Some(fields));
            return true;
        }
        if self.loading.get_untracked() || self.sending.get_untracked() || !self.fields().is_empty()
        {
            return false;
        }
        self.install(fields);
        self.edited();
        true
    }

    pub fn mailto(self, url: &url::Url, status: RwSignal<String>) {
        let Some(mailto) = Mailto::parse(url) else {
            status.set(text("mail-invalid-mailto"));
            return;
        };
        let fields = Fields {
            to: mailto.to,
            subject: mailto.subject,
            body: mailto.body,
            ..Default::default()
        };
        status.set(if self.prefill(fields) {
            String::new()
        } else {
            text("mail-existing-draft")
        });
        self.visible.set(true);
    }

    pub fn reply(self, from: &str, subject: &str) {
        let subject = if subject
            .get(..3)
            .is_some_and(|s| s.eq_ignore_ascii_case("Re:"))
        {
            subject.to_owned()
        } else {
            format!("Re: {subject}")
        };
        self.prefill(Fields {
            to: from.to_owned(),
            subject,
            ..Default::default()
        });
        self.visible.set(true);
    }

    fn send(self, mail: Mailbox) {
        if self.loading.get_untracked() || self.sending.get_untracked() {
            return;
        }
        if !transport::outgoing_configured() {
            mail.status.set(text("mail-config-smtp"));
            return;
        }
        let fields = self.fields();
        if [fields.to.trim(), fields.cc.trim(), fields.bcc.trim()]
            .iter()
            .all(|address| address.is_empty())
            || fields.body.trim().is_empty()
        {
            mail.status.set(text("mail-required"));
            return;
        }
        self.sending.set(true);
        mail.status.set(text("mail-sending"));
        let revision = self.revision.get_untracked();
        let store = self.store.get_untracked();
        mail.run_blocking(
            "Submit mail via SMTP",
            move || {
                if let Some(store) = &store {
                    store.save(revision, &fields)?;
                }
                let message = Outgoing {
                    to: fields.to,
                    cc: fields.cc,
                    bcc: fields.bcc,
                    subject: fields.subject,
                    plain: fields.body,
                    html: None,
                };
                transport::send_message(&message)?;
                // Persist the acknowledgement here even if the window has already closed.
                Ok(store.map_or(Ok(()), |store| store.sent(revision)))
            },
            move |result| {
                self.sending.set(false);
                match result {
                    Ok(cleanup) => {
                        let has_edits = self.revision.get_untracked() != revision;
                        if !has_edits {
                            self.install(Fields::default());
                            self.visible.set(false);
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

    pub fn view(self, mail: Mailbox) -> AnyView {
        let disabled = Signal::derive_local(move || self.loading.get());
        let send_disabled = Signal::derive_local(move || self.loading.get() || self.sending.get());
        let from = ["GDS_MAIL_FROM", "GDS_MAIL_SMTP_USER", "GDS_MAIL_USER"]
            .into_iter()
            .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()));
        let from = from.map(|address| {
            let label = format!("{} · {address}", text("mail-from"));
            AnyView::new(view! { text(class = "mail-status") {{label}} })
        });
        AnyView::new(view! {
            column(class = "mail-scroll") {
                column(class = "mail-page mail-compose") {
                    text(class = "mail-subject") {{text("mail-compose")}}
                    {from}
                    {move || self.loading.get().then(|| view! { text(class = "mail-status") {{text("mail-draft-loading")}} })}
                    {move || self.error.get().map(|msg| view! { text(class = "mail-status") {{msg}} })}
                    text(class = "mail-field-label") {{text("mail-to")}}
                    InputField(value = self.binding(self.to), label = text("mail-to"), disabled = disabled)
                    text(class = "mail-field-label") {{text("mail-cc")}}
                    InputField(value = self.binding(self.cc), label = text("mail-cc"), disabled = disabled)
                    text(class = "mail-field-label") {{text("mail-bcc")}}
                    InputField(value = self.binding(self.bcc), label = text("mail-bcc"), disabled = disabled)
                    text(class = "mail-field-label") {{text("mail-subject")}}
                    InputField(value = self.binding(self.subject), label = text("mail-subject"), disabled = disabled)
                    text(class = "mail-field-label") {{text("mail-message")}}
                    TextareaField(class = "mail-draft-body", value = self.binding(self.body), label = text("mail-message"), disabled = disabled)
                    row(class = "mail-actions") {
                        Button(size = ButtonSize::Sm, disabled = send_disabled, on:click = move |_| self.send(mail)) {{text("mail-send")}}
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                            on:click = move |_| self.visible.set(false)) {{text("mail-back")}}
                    }
                }
            }
        })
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
