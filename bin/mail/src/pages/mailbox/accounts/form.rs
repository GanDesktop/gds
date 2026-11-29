use super::{Page, Panel};
use crate::{
    entities::accounts::{Endpoint, Profile, Security, Settings},
    features::{
        accounts::{self, Passwords},
        transport::{Account, Protocol},
    },
};
use anyhow::{Context, Result};
use gds::{
    i18n::text_untracked as text,
    ui::button::{ButtonProps, ButtonSize, ButtonVariant},
};
use std::sync::Arc;
use zgui::prelude::*;
use zgui_ui::{
    InputProps, SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps,
    SelectValueProps,
};
use zgui_ui_primitives::Binding;

#[derive(Clone, Copy)]
struct Server {
    host: RwSignal<String>,
    port: RwSignal<String>,
    user: RwSignal<String>,
    password: RwSignal<String>,
    security: RwSignal<Security>,
}
#[derive(Clone, Copy)]
struct Form {
    name: RwSignal<String>,
    from: RwSignal<String>,
    imap: Server,
    smtp: Server,
    previous: StoredValue<Option<Profile>, LocalStorage>,
}

fn field(label: &'static str, value: RwSignal<String>, secure: bool) -> AnyView {
    let label = text(label);
    let value = Binding::controlled(Signal::derive_local(move || value.get()), move |next| {
        value.set(next)
    });
    AnyView::new(view! {row(class="mail-account-field") {
        text(class="mail-account-field-label") {{label.clone()}}
        Input(class="mail-account-input",label=label,value=value,secure=secure)
    }})
}

impl Server {
    fn new(previous: Option<&Endpoint>, default_port: u16) -> Self {
        Self {
            host: RwSignal::new(previous.map(|p| p.host.clone()).unwrap_or_default()),
            port: RwSignal::new(previous.map_or(default_port, |p| p.port).to_string()),
            user: RwSignal::new(previous.map(|p| p.user.clone()).unwrap_or_default()),
            password: RwSignal::new(String::new()),
            security: RwSignal::new(previous.map_or(Security::Tls, |p| p.security)),
        }
    }
    fn endpoint(self) -> Result<Endpoint> {
        Ok(Endpoint {
            host: self.host.get_untracked(),
            port: self
                .port
                .with_untracked(|p| p.trim().parse())
                .context(text("mail-account-invalid-port"))?,
            security: self.security.get_untracked(),
            user: self.user.get_untracked(),
        })
    }
    fn section(self, form: Form, page: Page, protocol: Protocol) -> AnyView {
        let incoming = matches!(protocol, Protocol::Imap);
        let choices = [
            (Security::Tls, "TLS"),
            (Security::Starttls, "STARTTLS"),
            (Security::PlainLocal, "mail-account-local"),
        ];
        let selected = Binding::controlled(
            Signal::derive_local(move || self.security.get().wire().to_owned()),
            move |value: String| {
                if let Some((s, _)) = choices.iter().find(|(s, _)| s.wire() == value) {
                    let previous = self.security.get_untracked();
                    let standard = |s| match (incoming, s) {
                        (true, Security::Tls) => 993,
                        (true, _) => 143,
                        (false, Security::Tls) => 465,
                        (false, Security::Starttls) => 587,
                        (false, Security::PlainLocal) => 25,
                    };
                    if self
                        .port
                        .with_untracked(|p| p.trim() == standard(previous).to_string())
                    {
                        self.port.set(standard(*s).to_string());
                    }
                    self.security.set(*s);
                }
            },
        );
        let busy = Signal::derive_local(move || page.busy.get());
        AnyView::new(view! {
            column(class="mail-account-section-box") {
                text(class="mail-account-section") {{if incoming {"IMAP"}else{"SMTP"}}}
                {field("mail-account-server",self.host,false)}
                {field("mail-account-port",self.port,false)}
                row(class="mail-account-field") {
                    text(class="mail-account-field-label") {{text("mail-account-security")}}
                    Select(value=selected) {
                        SelectTrigger(class="mail-account-select",label=text("mail-account-security")) {SelectValue()}
                        SelectContent {
                            {choices.into_iter().map(|(value,key)|{
                                let title=if value==Security::PlainLocal{text(key)}else{key.to_owned()};
                                view!{ SelectItem(value=value.wire(),text=title.clone()) {{title}} }.into_view()
                            }).collect::<Vec<_>>()}
                        }
                    }
                }
                {field("mail-account-username",self.user,false)}
                {field("mail-account-password",self.password,true)}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,class="mail-account-action",disabled=busy,on:click=move |_|form.test(page,protocol)) {{text(if incoming {"mail-account-test-imap"}else{"mail-account-test-smtp"})}}
            }
        })
    }
}

impl Form {
    fn passwords(self) -> Passwords {
        Passwords {
            imap: self.imap.password.get_untracked(),
            smtp: self.smtp.password.get_untracked(),
        }
    }
    fn settings(self, testing: Option<Protocol>) -> Result<Settings> {
        let unused = || Endpoint {
            host: String::new(),
            port: 1,
            security: Security::Tls,
            user: String::new(),
        };
        let (sent_mode, sent_folder) = self.previous.with_value(|p| {
            p.as_ref()
                .map(|p| (p.settings.sent_mode.clone(), p.settings.sent_folder.clone()))
                .unwrap_or_default()
        });
        Ok(Settings {
            name: self.name.get_untracked(),
            from: self.from.get_untracked(),
            imap: if matches!(testing, Some(Protocol::Smtp)) {
                unused()
            } else {
                self.imap.endpoint()?
            },
            smtp: if matches!(testing, Some(Protocol::Imap)) {
                unused()
            } else {
                self.smtp.endpoint()?
            },
            sent_mode,
            sent_folder,
        })
    }
    fn test(self, page: Page, protocol: Protocol) {
        let settings = match self.settings(Some(protocol)) {
            Ok(v) => v,
            Err(e) => {
                page.notice.set(e.to_string());
                return;
            }
        };
        let prior = self.previous.get_value();
        let password = self.passwords();
        page.task(
            "Test mail server authentication",
            move || accounts::test_connection(prior.as_ref(), &settings, &password, protocol),
            move |()| {
                page.notice.set(text(match protocol {
                    Protocol::Imap => "mail-account-imap-ok",
                    Protocol::Smtp => "mail-account-smtp-ok",
                }))
            },
        );
    }
    fn save(self, page: Page) {
        let settings = match self.settings(None) {
            Ok(v) => v,
            Err(e) => {
                page.notice.set(e.to_string());
                return;
            }
        };
        let prior = self.previous.get_value();
        let password = self.passwords();
        page.task(
            "Save mail account",
            move || {
                let p = accounts::save(prior.as_ref(), settings, password)?;
                if p.enabled {
                    accounts::registry()?.select(p.id)?;
                }
                Ok(p)
            },
            move |p| {
                self.imap.password.set(String::new());
                self.smtp.password.set(String::new());
                if p.enabled {
                    page.mail.profiles.activate(Account::Saved(Arc::new(p)));
                } else {
                    page.go(Panel::List);
                    page.reload();
                }
            },
        );
    }
}

pub(super) fn view(page: Page, previous: Option<Profile>) -> AnyView {
    let prior = previous.as_ref().map(|p| &p.settings);
    let form = Form {
        name: RwSignal::new(prior.map(|p| p.name.clone()).unwrap_or_default()),
        from: RwSignal::new(prior.map(|p| p.from.clone()).unwrap_or_default()),
        imap: Server::new(prior.map(|p| &p.imap), 993),
        smtp: Server::new(prior.map(|p| &p.smtp), 465),
        previous: StoredValue::new_local(previous.clone()),
    };
    let busy = Signal::derive_local(move || page.busy.get());
    AnyView::new(view! {
        column(class="mail-accounts-body") {
            text(class="mail-account-section") {{text(if previous.is_some() {"mail-account-edit"}else{"mail-account-add"})}}
            {field("mail-account-name",form.name,false)}
            {field("mail-account-from",form.from,false)}
            row(class="mail-account-servers") {
                {form.imap.section(form,page,Protocol::Imap)}
                {form.smtp.section(form,page,Protocol::Smtp)}
            }
            {previous.is_some().then(||view!{text(class="mail-status") {{text("mail-account-keep-secret")}}})}
            row(class="mail-accounts-actions") {
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|page.go(Panel::List)) {{text("mail-file-cancel")}}
                Button(size=ButtonSize::Sm,disabled=busy,on:click=move |_|form.save(page)) {{text("mail-account-save")}}
            }
        }
    })
}
