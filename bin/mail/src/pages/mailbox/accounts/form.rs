mod discovery;
mod ews;
mod network;
mod oauth;
mod sent;
use super::{Page, Panel};
use crate::features::accounts::discovery::Candidates;
use crate::widgets::field::LabeledInputProps;
use crate::{
    entities::accounts::{Endpoint, Profile, Security, Settings},
    features::{
        accounts::{self, Passwords},
        transport::{Account, Protocol},
    },
};
use anyhow::{Context, Result};
use discovery::{Review, Use};
use gds::{
    i18n::text_untracked as text,
    ui::{
        FormFieldProps, SelectFieldProps, SelectOption, TabsContentProps, TabsListProps, TabsProps,
        TabsTriggerProps, TabsVariant,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        disclosure::DisclosureIconProps,
    },
};
use std::sync::Arc;
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

#[derive(Clone, Copy)]
struct Server {
    host: RwSignal<String>,
    port: RwSignal<String>,
    user: RwSignal<String>,
    password: RwSignal<String>,
    choice: RwSignal<usize>,
    certificate: RwSignal<Option<(String, u16, Security, String)>>,
    security: RwSignal<Security>,
}
#[derive(Clone, Copy)]
struct Form {
    browser: oauth::Browser,
    ews: ews::Fields,
    network: network::Fields,
    name: RwSignal<String>,
    from: RwSignal<String>,
    tab: RwSignal<String>,
    connection_open: RwSignal<bool>,
    jmap_url: RwSignal<String>,
    jmap_bearer: RwSignal<bool>,
    jmap_account: RwSignal<String>,
    imap: Server,
    smtp: Server,
    sent: sent::Fields,
    review: RwSignal<Option<Review>>,
    candidates: RwSignal<Candidates>,
    found_for: RwSignal<String>,
    previous: StoredValue<Option<Profile>, LocalStorage>,
}

pub(super) fn field(label: &'static str, value: RwSignal<String>, secure: bool) -> AnyView {
    let value = Binding::controlled(Signal::derive_local(move || value.get()), move |next| {
        value.set(next)
    });
    AnyView::new(view! { LabeledInput(label=text(label), value=value, secure=secure) })
}

impl Server {
    fn new(previous: Option<&Endpoint>, default_port: u16) -> Self {
        Self {
            host: RwSignal::new(previous.map(|p| p.host.clone()).unwrap_or_default()),
            port: RwSignal::new(previous.map_or(default_port, |p| p.port).to_string()),
            user: RwSignal::new(previous.map(|p| p.user.clone()).unwrap_or_default()),
            password: RwSignal::new(String::new()),
            choice: RwSignal::new(0),
            certificate: RwSignal::new(None),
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
        let password_login = form
            .previous
            .with_value(|p| p.as_ref().is_none_or(|p| p.settings.oauth.is_none()));
        let gmail_host = if incoming {
            "imap.gmail.com"
        } else {
            "smtp.gmail.com"
        };
        let security_label = NodeRef::new();
        let security_options: Vec<SelectOption> = choices
            .into_iter()
            .map(|(value, key)| {
                let title = if value == Security::PlainLocal {
                    text(key)
                } else {
                    key.to_owned()
                };
                SelectOption::new(value.wire(), title)
            })
            .collect();
        AnyView::new(view! {
            column(class="mail-account-section-box") {
                {self.choices(form,protocol)}
                row(class="mail-account-pair") {
                    column(class="mail-account-host") {{field("mail-account-server",self.host,false)}}
                    column(class="mail-account-port") {{field("mail-account-port",self.port,false)}}
                }
                FormField(
                    label = text("mail-account-security"),
                    label_ref = security_label,
                    class = "mail-account-field",
                ) {
                    SelectField(
                        value = selected,
                        options = security_options,
                        labelled_by = security_label,
                        label = text("mail-account-security"),
                        class = "mail-account-select",
                    )
                }
                {field("mail-account-username",self.user,false)}
                {password_login.then(||field("mail-account-password",self.password,true))}
                {move || (password_login && self.host.with(|host| host.trim().trim_end_matches('.').eq_ignore_ascii_case(gmail_host)))
                    .then(||view!{text(class="mail-account-secondary"){{text("mail-account-google-app-password")}}})}
                {form.previous.with_value(|p|p.as_ref().is_some_and(|p|p.settings.oauth.is_none())).then(||view!{text(class="mail-account-secondary"){{text("mail-account-keep-secret")}}})}
                row(class="mail-accounts-actions") {
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|form.request(page,Use::Test(protocol))) {{text(if incoming {"mail-account-test-imap"}else{"mail-account-test-smtp"})}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|self.inspect(page,protocol,form)) {{text("mail-account-inspect")}}
                }
                {move || self.certificate.get().filter(|(host,port,mode,_)|
                    &self.host.get()==host && self.port.get()==port.to_string() && self.security.get()==*mode)
                    .map(|(_,_,_,detail)|view!{text(class="mail-certificate") {{detail}}})}
            }
        })
    }
}

impl Form {
    fn connection(self) -> impl FnOnce() -> Result<crate::shared::network::Route> + Send {
        let prior = self.previous.get_value();
        let network = self.network.settings();
        let supplied = self.network.login();
        move || accounts::route(prior.as_ref(), &network?, supplied)
    }
    fn passwords(self) -> Passwords {
        Passwords {
            imap: self.imap.password.get_untracked(),
            smtp: if self.jmap_url.with_untracked(|s| s.trim().is_empty())
                && self.ews.settings(self).is_none()
            {
                self.smtp.password.get_untracked()
            } else {
                self.imap.password.get_untracked()
            },
            proxy: self.network.login(),
        }
    }
    fn identity(self) -> Result<Settings> {
        let unused = || Endpoint {
            host: String::new(),
            port: 1,
            security: Security::Tls,
            user: String::new(),
        };
        let (sent_mode, sent_folder) = self.sent.settings();
        Ok(Settings {
            name: self.name.get_untracked(),
            from: self.from.get_untracked(),
            network: self.network.settings()?,
            sent_mode,
            sent_folder,
            imap: unused(),
            smtp: unused(),
            ews: None,
            jmap: None,
            oauth: self
                .previous
                .with_value(|p| p.as_ref().and_then(|p| p.settings.oauth.clone())),
        })
    }

    fn settings(self, testing: Option<Protocol>) -> Result<Settings> {
        let mut settings = self.identity()?;
        let jmap = self
            .jmap_url
            .with_untracked(|s| !s.trim().is_empty())
            .then(|| crate::entities::accounts::jmap::Jmap {
                bearer: self.jmap_bearer.get_untracked(),
                session_url: self.jmap_url.get_untracked().trim().into(),
                user: self.imap.user.get_untracked().trim().into(),
                account_id: Some(self.jmap_account.get_untracked().trim().to_owned())
                    .filter(|s| !s.is_empty()),
            });
        let ews = self.ews.settings(self);
        let endpoint = jmap
            .as_ref()
            .map(|j| j.endpoint())
            .transpose()?
            .or(ews.as_ref().map(|e| e.endpoint()).transpose()?)
            .or_else(|| {
                self.previous.with_value(|p| {
                    p.as_ref()
                        .filter(|p| p.settings.graph().is_some())
                        .map(|p| p.settings.imap.clone())
                })
            });
        if let Some(endpoint) = endpoint {
            settings.imap = endpoint.clone();
            settings.smtp = endpoint;
        } else {
            if !matches!(testing, Some(Protocol::Smtp)) {
                settings.imap = self.imap.endpoint()?;
            }
            if !matches!(testing, Some(Protocol::Imap)) {
                settings.smtp = self.smtp.endpoint()?;
            }
        }
        settings.ews = ews;
        settings.jmap = jmap;
        Ok(settings)
    }
    fn test(self, page: Page, protocol: Protocol, settings: Settings) {
        let prior = self.previous.get_value();
        let password = self.passwords();
        let jmap = settings.jmap.is_some();
        let graph = settings.graph().is_some();
        let ews = settings.ews.is_some();
        page.task(
            "Test mail server authentication",
            move || accounts::test_connection(prior.as_ref(), &settings, &password, protocol),
            move |()| {
                page.notice.set(text(if ews {
                    "mail-ews-check-ok"
                } else if graph {
                    "mail-graph-check-ok"
                } else if jmap {
                    "mail-account-jmap-ok"
                } else {
                    match protocol {
                        Protocol::Imap => "mail-account-imap-ok",
                        Protocol::Smtp => "mail-account-smtp-ok",
                    }
                }))
            },
        );
    }
    fn save(self, page: Page, settings: Settings, use_incoming_code: bool) {
        let prior = self.previous.get_value();
        let mut password = self.passwords();
        if use_incoming_code {
            password.smtp.clone_from(&password.imap);
        }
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
        ews: ews::Fields::new(prior.and_then(|p| p.ews.as_ref())),
        network: network::Fields::new(prior.map(|s| s.network.clone()).unwrap_or_default()),
        browser: oauth::Browser::new(prior.and_then(|p| p.oauth.as_ref())),
        name: RwSignal::new(prior.map(|p| p.name.clone()).unwrap_or_default()),
        from: RwSignal::new(prior.map(|p| p.from.clone()).unwrap_or_default()),
        jmap_bearer: RwSignal::new(
            prior
                .and_then(|s| s.jmap.as_ref())
                .is_some_and(|j| j.bearer),
        ),
        jmap_url: RwSignal::new(
            prior
                .and_then(|s| s.jmap.as_ref())
                .map(|j| j.session_url.clone())
                .unwrap_or_default(),
        ),
        jmap_account: RwSignal::new(
            prior
                .and_then(|s| s.jmap.as_ref())
                .and_then(|j| j.account_id.clone())
                .unwrap_or_default(),
        ),
        connection_open: RwSignal::new(previous.is_some()),
        tab: RwSignal::new(
            if prior.is_some_and(|p| p.ews.is_some()) {
                "ews"
            } else if prior.is_some_and(|p| p.jmap.is_some()) {
                "jmap"
            } else if prior.is_some_and(|p| p.oauth.is_some()) {
                "oauth"
            } else {
                "imap"
            }
            .into(),
        ),
        imap: Server::new(prior.map(|p| &p.imap), 993),
        smtp: Server::new(prior.map(|p| &p.smtp), 465),
        sent: sent::Fields::new(prior),
        review: RwSignal::new(None),
        candidates: RwSignal::new(Candidates::default()),
        found_for: RwSignal::new(String::new()),
        previous: StoredValue::new_local(previous.clone()),
    };
    let editing = previous.is_some();
    AnyView::new(view! {
        column(class="mail-accounts-stage") {
            column(class="mail-accounts-stage",class:mail-hidden=move||form.review.with(Option::is_some)) {
                {fields(page,form,editing)}
            }
            {move ||form.review.get().map(|r|form.confirmation(page,r))}
        }
    })
}

fn fields(page: Page, form: Form, editing: bool) -> AnyView {
    let busy = Signal::derive_local(move || page.busy.get());
    let save = AnyView::new(move || {
        form.connection_open.get().then(|| {
            AnyView::new(view! {
                Button(size=ButtonSize::Sm, disabled=Signal::derive_local(move ||
                    page.busy.get() && !form.browser.waiting.get()), on:click=move |_| {
                    if form.browser.waiting.get_untracked() {
                        form.browser.cancel();
                    } else if form.tab.get_untracked() == "oauth" {
                        form.browser.start(page, form);
                    } else {
                        form.request(page, Use::Save);
                    }
                }) {{move || if form.browser.waiting.get() {
                    text("mail-file-cancel")
                } else if form.tab.get() == "oauth" {
                    form.browser.sign_in_label()
                } else {
                    text("mail-account-save")
                }}}
            })
        })
    });
    let body = AnyView::new(view! {
        column(class="mail-accounts-body") {
            column(class="mail-account-identity-fields") {
                {field("mail-account-from",form.from,false)}
                row(class="mail-accounts-actions") {
                    {move||(!editing && (!form.connection_open.get() || form.tab.get()!="oauth")).then(||AnyView::new(view!{
                        row(class="mail-accounts-actions") {
                            Button(size=ButtonSize::Sm,disabled=busy,on:click=move |_|form.browser.standard("google",page,form)) {{text("mail-oauth-google-connect")}}
                            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|form.browser.standard("microsoft",page,form)) {{text("mail-oauth-microsoft-connect")}}
                        }
                    }))}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|form.discover(page)) {{text("mail-account-discover")}}
                }
            }
            {if editing {
                connection_fields(page, form)
            } else {
                AnyView::new(view! {
                    column {
                        Button(size=ButtonSize::Sm, variant=ButtonVariant::Ghost,
                            class="mail-account-option", a11y:label=text("mail-account-connection-settings"),
                            disabled=busy, toggled=Signal::derive_local(move || form.connection_open.get()),
                            on:click=move |_| form.connection_open.update(|open| *open = !*open)) {
                            DisclosureIcon(size = 14.0, open=Signal::derive_local(move || form.connection_open.get()))
                            text {{text("mail-account-connection-settings")}}
                        }
                        {move || form.connection_open.get().then(|| connection_fields(page,form))}
                    }
                })
            }}
            {form.previous.get_value().map(|p|page.management(p))}
        }
    });
    page.screen(
        text(if editing {
            "mail-account-edit"
        } else {
            "mail-account-add"
        }),
        Some(move || page.go(Panel::List)),
        Some(save),
        body,
    )
}

fn connection_fields(page: Page, form: Form) -> AnyView {
    let busy = Signal::derive_local(move || page.busy.get());
    let tab = Binding::controlled(Signal::derive_local(move || form.tab.get()), move |next| {
        form.tab.set(next)
    });
    AnyView::new(view! {
        column(class="mail-account-section-box") {
            {field("mail-account-name",form.name,false)}
            Tabs(value=tab,class="mail-account-tabs"){
                TabsList(variant=TabsVariant::Underline,class="mail-account-tab-list"){
                    TabsTrigger(value="imap",a11y:label=text("mail-account-incoming")){{text("mail-account-incoming")}}
                    TabsTrigger(value="smtp",a11y:label=text("mail-account-outgoing")){{text("mail-account-outgoing")}}
                    TabsTrigger(value="oauth",a11y:label=text("mail-oauth-tab")){{text("mail-oauth-tab")}}
                    TabsTrigger(value="jmap",a11y:label="JMAP"){{"JMAP"}}
                    TabsTrigger(value="ews",a11y:label="EWS"){{"EWS"}}
                    TabsTrigger(value="network",a11y:label=text("mail-network-tab")){{text("mail-network-tab")}}
                }
                TabsContent(value="ews",class="mail-account-tab-panel"){{form.ews.view(form,page)}}
                TabsContent(value="jmap",class="mail-account-tab-panel"){column(class="mail-account-section-box"){
                    text(class="mail-account-secondary") {{text("mail-account-jmap-hint")}}
                    {field("mail-account-jmap-url",form.jmap_url,false)}
                    {field("mail-account-username",form.imap.user,false)}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|form.jmap_bearer.update(|b| *b = !*b)) {{move||text(if form.jmap_bearer.get(){"mail-account-jmap-bearer"}else{"mail-account-jmap-basic"})}}
                    {field("mail-account-jmap-secret",form.imap.password,true)}
                    {field("mail-account-jmap-account",form.jmap_account,false)}
                    row(class="mail-accounts-actions"){
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|form.request(page,Use::Test(Protocol::Imap))) {{text("mail-account-jmap-mail")}}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|form.request(page,Use::Test(Protocol::Smtp))) {{text("mail-account-jmap-submit")}}
                    }
                }}
                TabsContent(value="oauth",class="mail-account-tab-panel"){{form.browser.view(page,form)}}
                TabsContent(value="imap",class="mail-account-tab-panel"){{form.imap.section(form,page,Protocol::Imap)}}
                TabsContent(value="network",class="mail-account-tab-panel"){{form.network.view(page)}}
                TabsContent(value="smtp",class="mail-account-tab-panel"){
                    {form.smtp.section(form,page,Protocol::Smtp)}
                    {move||if form.jmap_url.with(|s|!s.trim().is_empty()) || form.ews.configured() || form.previous.with_value(|p|p.as_ref().is_some_and(|v|v.settings.graph().is_some())) {
                        AnyView::new(view!{text(class="mail-account-secondary") {{text("mail-account-sent-managed")}}})
                    } else {form.sent.view()}}
                }
            }
        }
    })
}
