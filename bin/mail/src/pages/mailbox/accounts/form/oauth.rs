//! Browser-sign-in preferences live next to the existing per-protocol account tests.
use super::*;
use crate::{
    entities::accounts::oauth::{Provider, Registration},
    features::accounts::oauth::{Flow, Revoked},
};
use gds::{app::Gds, ui::LinkProps};
use std::sync::atomic::{AtomicBool, Ordering};
use zgui::reactive::UnsyncCallback;

#[derive(Clone, Copy)]
pub(super) struct Browser {
    kind: RwSignal<String>,
    custom_registration: RwSignal<bool>,
    id: RwSignal<String>,
    secret: RwSignal<String>,
    tenant: RwSignal<String>,
    graph_mailbox: RwSignal<String>,
    graph_send: RwSignal<bool>,
    graph_write: RwSignal<bool>,
    graph_test: StoredValue<Option<String>, LocalStorage>,
    issuer: RwSignal<String>,
    scope: RwSignal<String>,
    confirm: RwSignal<bool>,
    pub(super) waiting: RwSignal<bool>,
    cancel: StoredValue<Arc<AtomicBool>>,
}
impl Browser {
    pub fn new(prior: Option<&Registration>) -> Self {
        let mut kind = "google";
        let (mut tenant, mut issuer, mut scope) = ("common", "", "");
        let mut graph = None;
        if let Some(reg) = prior {
            match &reg.service {
                Provider::Google => {}
                Provider::MicrosoftGraph(g) => {
                    kind = "graph";
                    tenant = &g.tenant;
                    graph = Some(g);
                }
                Provider::Microsoft { tenant: t } => {
                    kind = "microsoft";
                    tenant = t;
                }
                Provider::Custom {
                    issuer: i,
                    scope: s,
                } => {
                    kind = "custom";
                    issuer = i;
                    scope = s;
                }
            }
        }
        let flag = Arc::new(AtomicBool::new(false));
        let cleanup = flag.clone();
        zgui::reactive::on_cleanup_local(move || cleanup.store(true, Ordering::Release));
        Self {
            kind: RwSignal::new(kind.into()),
            custom_registration: RwSignal::new(false),
            graph_mailbox: RwSignal::new(graph.and_then(|g| g.mailbox.clone()).unwrap_or_default()),
            graph_send: RwSignal::new(graph.is_some_and(|g| g.send)),
            graph_write: RwSignal::new(graph.is_some_and(|g| g.write)),
            graph_test: StoredValue::new_local(graph.and_then(|g| g.test_origin.clone())),
            id: RwSignal::new(prior.map(|r| r.client_id.clone()).unwrap_or_default()),
            secret: RwSignal::new(String::new()),
            tenant: RwSignal::new(tenant.into()),
            issuer: RwSignal::new(issuer.into()),
            scope: RwSignal::new(scope.into()),
            confirm: RwSignal::new(false),
            waiting: RwSignal::new(false),
            cancel: StoredValue::new(flag),
        }
    }
    fn graph(self, tenant: String) -> crate::entities::accounts::graph::Graph {
        crate::entities::accounts::graph::Graph {
            tenant,
            mailbox: Some(self.graph_mailbox.get_untracked().trim().to_owned())
                .filter(|m| !m.is_empty()),
            write: self.graph_write.get_untracked(),
            send: self.graph_send.get_untracked(),
            test_origin: self.graph_test.get_value(),
        }
    }
    pub(super) fn cancel(self) {
        self.cancel.with_value(|c| c.store(true, Ordering::Release));
    }
    pub(super) fn standard(self, kind: &str, page: Page, form: Form) {
        self.select(kind.into());
        self.custom_registration.set(false);
        form.tab.set("oauth".into());
        form.connection_open.set(true);
        self.start(page, form);
    }
    fn select(self, provider: String) {
        if self.kind.get_untracked() != provider {
            self.id.set(String::new());
            self.secret.set(String::new());
            self.custom_registration.set(false);
            self.kind.set(provider);
        }
    }
    pub(super) fn sign_in_label(self) -> String {
        text(match self.kind.get().as_str() {
            "google" => "mail-oauth-google-connect",
            "microsoft" => "mail-oauth-microsoft-connect",
            _ => "mail-oauth-connect",
        })
    }
    pub fn start(self, page: Page, form: Form) {
        if page.busy.get_untracked() {
            return;
        }
        let service = match self.kind.get_untracked().as_str() {
            "graph" => {
                Provider::MicrosoftGraph(self.graph(self.tenant.get_untracked().trim().into()))
            }
            "microsoft" => Provider::Microsoft {
                tenant: self.tenant.get_untracked().trim().into(),
            },
            "custom" => Provider::Custom {
                issuer: self.issuer.get_untracked().trim().into(),
                scope: self.scope.get_untracked().trim().into(),
            },
            _ => Provider::Google,
        };
        if form.from.with_untracked(|from| from.trim().is_empty()) {
            page.notice.set(text("mail-account-enter-address"));
            return;
        }
        let standard = !self.custom_registration.get_untracked();
        let standard_google = standard && service == Provider::Google;
        let standard_microsoft = standard && matches!(service, Provider::Microsoft { .. });
        let client_id = self.id.get_untracked().trim().to_owned();
        let unavailable = text("mail-oauth-google-unavailable");
        let reconnect = text("mail-oauth-google-custom-reconnect");
        let microsoft_unavailable = text("mail-oauth-microsoft-unavailable");
        let settings = if (standard_google || standard_microsoft)
            && form.previous.with_value(Option::is_none)
        {
            form.identity()
        } else {
            form.settings(None)
        };
        let settings = match settings {
            Ok(s) => s,
            Err(e) => {
                page.notice.set(e.to_string());
                return;
            }
        };
        let cancel = self.cancel.get_value();
        cancel.store(false, Ordering::Release);
        let secret = self.secret.get_untracked();
        let supplied = form.network.login();
        let previous = form.previous.get_value();
        page.busy.set(true);
        self.waiting.set(true);
        page.notice.set(text("mail-oauth-prepare"));
        page.mail.tasks.run_blocking(
            "Prepare browser authorization",
            move || {
                let (client_id, secret) = if standard_google {
                    google_registration(previous.as_ref(), unavailable, reconnect)?
                } else if standard_microsoft {
                    // Reconnect using the original public client, even after an installer update.
                    let saved = previous
                        .as_ref()
                        .and_then(|p| p.settings.oauth.as_ref())
                        .filter(|r| matches!(r.service, Provider::Microsoft { .. }));
                    let id = if let Some(saved) = saved {
                        saved.client_id.clone()
                    } else {
                        accounts::oauth::microsoft_desktop()
                            .context(microsoft_unavailable.clone())?
                            .context(microsoft_unavailable)?
                    };
                    (id, String::new())
                } else {
                    (client_id, secret)
                };
                let client = Registration { service, client_id };
                let route = accounts::route(previous.as_ref(), &settings.network, supplied)?;
                Flow::begin(settings, client, secret, route)
            },
            move |result| {
                if self.waiting.try_get_untracked() != Some(true) {
                    return;
                }
                let flow = match result {
                    Ok(f) if !cancel.load(Ordering::Acquire) => f,
                    otherwise => {
                        page.busy.set(false);
                        self.waiting.set(false);
                        page.notice.set(if cancel.load(Ordering::Acquire) {
                            text("mail-oauth-cancelled")
                        } else {
                            otherwise
                                .err()
                                .map(|e| format!("{e:#}"))
                                .unwrap_or_default()
                        });
                        return;
                    }
                };
                Gds::current().ui().open_url(flow.url().as_str());
                page.notice.set(text("mail-oauth-wait"));
                let prior = form.previous.get_value();
                let query = cancel.clone();
                page.mail.tasks.run_blocking(
                    "Complete browser authorization",
                    move || {
                        let profile = flow.finish(
                            prior.as_ref(),
                            &query,
                            crate::features::transport::verify_delegated_mailbox,
                        )?;
                        accounts::registry()?.select(profile.id)?;
                        Ok(profile)
                    },
                    move |result| {
                        if self.waiting.try_get_untracked() != Some(true) {
                            return;
                        }
                        self.waiting.set(false);
                        page.busy.set(false);
                        self.secret.set(String::new());
                        match result {
                            Ok(p) => page.mail.profiles.activate(Account::Saved(Arc::new(p))),
                            Err(_) if cancel.load(Ordering::Acquire) => {
                                page.notice.set(text("mail-oauth-cancelled"))
                            }
                            Err(e) => page.notice.set(sign_in_error(&e)),
                        }
                    },
                );
            },
        );
    }
    fn revoke(self, page: Page, p: Profile) {
        page.task(
            "Disconnect account authorization",
            move || accounts::oauth::disconnect(&p),
            move |(p, status)| {
                let id = p.id;
                page.items.update(|list| {
                    if let Some(row) = list.iter_mut().find(|r| r.id == id) {
                        *row = p
                    }
                });
                page.mail.sync.accounts(page.mail);
                page.go(Panel::List);
                let notice = text(match status {
                    Revoked::Provider => "mail-oauth-revoked",
                    Revoked::Local => "mail-oauth-local",
                    Revoked::Unavailable => "mail-oauth-revoke-offline",
                });
                if page.active(id) {
                    page.task(
                        "Switch from disconnected account",
                        || Account::start(None),
                        move |next| {
                            page.mail.profiles.show_after_switch(next, notice);
                        },
                    );
                } else {
                    page.notice.set(notice);
                }
            },
        );
    }
    pub fn view(self, page: Page, form: Form) -> AnyView {
        let provider =
            Binding::controlled(Signal::derive_local(move || self.kind.get()), move |s| {
                self.select(s)
            });
        let busy = Signal::derive_local(move || page.busy.get());
        let prior = form
            .previous
            .get_value()
            .filter(|p| p.settings.oauth.is_some() && !p.credential.is_nil());
        let provider_options = vec![
            SelectOption::new("google", "Gmail / Google Workspace"),
            SelectOption::new("graph", "Exchange Online · Microsoft Graph"),
            SelectOption::new("microsoft", "Microsoft 365 / Outlook.com"),
            SelectOption::new("custom", text("mail-oauth-custom")),
        ];
        AnyView::new(view! {column(class="mail-account-section-box"){
            text(class="mail-account-secondary"){{text("mail-oauth-intro")}}
            SelectField(
                value = provider,
                options = provider_options,
                label = text("mail-oauth-service"),
                class = "mail-account-select",
            ) {}
            {move||{
                let provider=match self.kind.get().as_str(){
                    "custom"=>{let issuer=self.issuer.get(); if issuer.trim().is_empty(){return None} Provider::Custom{issuer:issuer.trim().to_owned(),scope:String::new()}},
                    "graph"=>Provider::MicrosoftGraph(self.graph(self.tenant.get().trim().to_owned())),
                    "microsoft"=>Provider::Microsoft{tenant:self.tenant.get().trim().to_owned()},
                    _=>return None,
                };
                let uri=format!("http://127.0.0.1{}",provider.callback_path());
                Some(AnyView::new(view!{text(class="mail-account-secondary"){{gds::t_untracked!("mail-oauth-return",uri=uri)}}}))
            }}
            {move||match self.kind.get().as_str(){
                "google"=>Some("mail-oauth-google-owner"),
                "microsoft"=>Some("mail-oauth-microsoft-owner"),
                _=>None,
            }.map(|key|AnyView::new(view!{text(class="mail-account-secondary"){{text(key)}}}))}
            {move||{
                let (custom,standard)=match self.kind.get().as_str(){
                    "google"=>("mail-oauth-google-advanced","mail-oauth-google-standard"),
                    "microsoft"=>("mail-oauth-microsoft-advanced","mail-oauth-microsoft-standard"),
                    _=>return None,
                };
                Some(AnyView::new(view!{
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|self.custom_registration.update(|v| *v = !*v)) {{move||text(if self.custom_registration.get(){standard}else{custom})}}
                }))
            }}
            {move||(!matches!(self.kind.get().as_str(),"google"|"microsoft") || self.custom_registration.get()).then(||field("mail-oauth-client",self.id,false))}
            {move||(self.kind.get()=="microsoft").then(||field("mail-oauth-tenant",self.tenant,false))}
            {move||(self.kind.get()=="graph").then(||AnyView::new(view!{column(class="mail-account-section-box"){
                {field("mail-graph-tenant",self.tenant,false)}
                {field("mail-graph-mailbox",self.graph_mailbox,false)}
                text(class="mail-account-secondary") {{text("mail-graph-hint")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.graph_write.update(|v| *v = !*v)) {{move||text(if self.graph_write.get(){"mail-graph-write-on"}else{"mail-graph-write-off"})}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.graph_send.update(|v| *v = !*v)) {{move||text(if self.graph_send.get(){"mail-graph-send-on"}else{"mail-graph-send-off"})}}
            }}))}
            {prior.clone().filter(|p|p.settings.graph().is_some()).map(|p|{
                let account=StoredValue::new_local(Account::Saved(Arc::new(p)));
                AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|{
                    let a=account.get_value();
                    page.task("Check Graph delegated scopes",move||crate::features::transport::graph::session(&a),move|caps|{
                        let labels=[("read","mail-graph-read"),("write","mail-graph-write-on"),("sendScope","mail-graph-send-on")];
                        let rights=labels.into_iter().filter(|(key,_)|caps[*key].as_bool()==Some(true)).map(|(_,label)|text(label)).collect::<Vec<_>>().join(" · ");
                        page.notice.set(format!("{} · {rights}",caps["mailbox"].as_str().unwrap_or_default()));
                    })
                }){{text("mail-graph-check")}}})
            })}
            {move||(self.kind.get()=="custom").then(||AnyView::new(view!{column(class="mail-account-section-box"){
                {field("mail-oauth-issuer",self.issuer,false)}
                {field("mail-oauth-scopes",self.scope,false)}
                text(class="mail-account-secondary"){{text("mail-oauth-custom-hint")}}
            }}))}
            {move||(self.kind.get()=="custom" || (self.kind.get()=="google" && self.custom_registration.get())).then(||field("mail-oauth-secret",self.secret,true))}
            {move||(self.kind.get()=="microsoft").then(||AnyView::new(view!{row(class="mail-accounts-actions"){
                {move||(self.tenant.get()!="organizations").then(||AnyView::new(view!{
                    Link(
                        href = "https://account.live.com/consent/Manage",
                        external = true,
                        on_open = UnsyncCallback::new(|url: String| Gds::current().ui().open_url(url)),
                    ) {{text("mail-oauth-personal-permissions")}}
                }))}
                {move||(self.tenant.get()!="consumers").then(||AnyView::new(view!{
                    Link(
                        href = "https://myapplications.microsoft.com/",
                        external = true,
                        on_open = UnsyncCallback::new(|url: String| Gds::current().ui().open_url(url)),
                    ) {{text("mail-oauth-work-permissions")}}
                }))}
            }}))}
            {prior.map(|p|{let prior=StoredValue::new_local(p);
                AnyView::new(view!{column(class="mail-account-section-box"){
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|self.confirm.set(true)){{text("mail-oauth-disconnect")}}
                    {move||self.confirm.get().then(||AnyView::new(view!{column(class="mail-account-section-box"){
                        text{{text("mail-oauth-revoke-confirm")}}
                        row(class="mail-accounts-actions"){
                            Button(size=ButtonSize::Sm,variant=ButtonVariant::Destructive,disabled=busy,on:click=move |_|self.revoke(page,prior.get_value())){{text("mail-oauth-disconnect")}}
                            Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|self.confirm.set(false)){{text("mail-file-cancel")}}
                        }
                    }}))}
                }})
            })}
        }})
    }
}

fn sign_in_error(error: &anyhow::Error) -> String {
    use accounts::oauth::GmailProfileError;
    let Some(problem) = error.downcast_ref::<GmailProfileError>() else {
        return format!("{error:#}");
    };
    text(match problem {
        GmailProfileError::Disabled => "mail-google-profile-disabled",
        GmailProfileError::Scope => "mail-google-profile-scope",
        GmailProfileError::Forbidden => "mail-google-profile-forbidden",
        GmailProfileError::Unauthenticated => "mail-google-profile-unauthenticated",
        GmailProfileError::Retry => "mail-google-profile-retry",
        GmailProfileError::Connection => "mail-google-profile-connection",
        GmailProfileError::Other => "mail-google-profile-other",
    })
}

fn google_registration(
    previous: Option<&Profile>,
    unavailable: String,
    reconnect: String,
) -> Result<(String, String)> {
    let installed = accounts::oauth::google_desktop();
    if let Some((profile, saved)) = previous.and_then(|p| {
        let saved = p.settings.oauth.as_ref()?;
        (saved.service == Provider::Google && !saved.client_id.is_empty()).then_some((p, saved))
    }) {
        if let Ok(Some((id, secret))) = installed
            && id == saved.client_id
        {
            return Ok((id, secret));
        }
        anyhow::ensure!(!profile.credential.is_nil(), reconnect);
        // Flow::finish uses the keyring secret for this same registration.
        return Ok((saved.client_id.clone(), String::new()));
    }
    installed.context(unavailable.clone())?.context(unavailable)
}
