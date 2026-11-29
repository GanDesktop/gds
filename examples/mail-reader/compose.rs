use gds::{
    i18n::text_untracked as text,
    ui::{
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::{InputFieldProps, TextareaFieldProps},
    },
};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

use crate::{
    mailbox::Mailbox,
    transport::{self, Outgoing},
};

#[derive(Clone, Copy)]
pub(super) struct Draft {
    pub visible: RwSignal<bool>,
    pub sending: RwSignal<bool>,
    to: RwSignal<String, LocalStorage>,
    subject: RwSignal<String, LocalStorage>,
    body: RwSignal<String, LocalStorage>,
}

impl Draft {
    pub fn new() -> Self {
        Self {
            visible: RwSignal::new(false),
            sending: RwSignal::new(false),
            to: RwSignal::new_local(String::new()),
            subject: RwSignal::new_local(String::new()),
            body: RwSignal::new_local(String::new()),
        }
    }

    pub fn reply(self, from: &str, subject: &str) {
        if self.to.get_untracked().is_empty()
            && self.subject.get_untracked().is_empty()
            && self.body.get_untracked().is_empty()
        {
            self.to.set(from.to_owned());
            let subject = if subject
                .get(..3)
                .is_some_and(|s| s.eq_ignore_ascii_case("Re:"))
            {
                subject.to_owned()
            } else {
                format!("Re: {subject}")
            };
            self.subject.set(subject);
        }
        self.visible.set(true);
    }

    fn send(self, mail: Mailbox) {
        if self.sending.get_untracked() {
            return;
        }
        if !transport::outgoing_configured() {
            mail.status.set(text("mail-config-smtp"));
            return;
        }
        let message = Outgoing {
            to: self.to.get_untracked(),
            subject: self.subject.get_untracked(),
            plain: self.body.get_untracked(),
            html: None,
        };
        if message.to.trim().is_empty() || message.plain.trim().is_empty() {
            mail.status.set(text("mail-required"));
            return;
        }
        self.sending.set(true);
        mail.status.set(text("mail-sending"));
        mail.run_blocking(
            "Submit mail via SMTP",
            move || transport::send_message(&message),
            move |result| {
                self.sending.set(false);
                match result {
                    Ok(()) => {
                        self.to.set(String::new());
                        self.subject.set(String::new());
                        self.body.set(String::new());
                        self.visible.set(false);
                        mail.status.set(text("mail-sent"));
                    }
                    Err(err) => mail.status.set(err.to_string()),
                }
            },
        );
    }

    pub fn view(self, mail: Mailbox) -> AnyView {
        let disabled = Signal::derive_local(move || self.sending.get());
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
                    text(class = "mail-field-label") {{text("mail-to")}}
                    InputField(value = Binding::from(self.to), label = text("mail-to"), disabled = disabled)
                    text(class = "mail-field-label") {{text("mail-subject")}}
                    InputField(value = Binding::from(self.subject), label = text("mail-subject"), disabled = disabled)
                    text(class = "mail-field-label") {{text("mail-message")}}
                    TextareaField(class = "mail-draft-body", value = Binding::from(self.body), label = text("mail-message"), disabled = disabled)
                    row(class = "mail-actions") {
                        Button(size = ButtonSize::Sm, disabled = disabled, on:click = move |_| self.send(mail)) {{text("mail-send")}}
                        Button(size = ButtonSize::Sm, disabled = disabled, variant = ButtonVariant::Ghost,
                            on:click = move |_| self.visible.set(false)) {{text("mail-back")}}
                    }
                }
            }
        })
    }
}
