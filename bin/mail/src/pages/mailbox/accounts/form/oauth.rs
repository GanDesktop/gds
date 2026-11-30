//! Browser-sign-in preferences live next to the existing per-protocol account tests.
use super::*;
use crate::{
    entities::accounts::oauth::{Provider, Registration},
    features::accounts::oauth::{Flow, Revoked},
};
use gds::app::Gds;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy)]
pub(super) struct Browser {
    kind: RwSignal<String>,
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
        let client = Registration {
            service,
            client_id: self.id.get_untracked().trim().into(),
        };
        let settings = match form.settings(None) {
            Ok(s) => s,
            Err(e) => {
                page.notice.set(e.to_string());
                return;
            }
        };
        let cancel = self.cancel.get_value();
        cancel.store(false, Ordering::Release);
        let secret = self.secret.get_untracked();
        let supplied = form.passwords().proxy;
        let previous = form.previous.get_value();
        page.busy.set(true);
        self.waiting.set(true);
        page.notice.set(text("mail-oauth-prepare"));
        page.mail.run_blocking(
            "Prepare browser authorization",
            move || {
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
                        page.notice.set(
                            otherwise
                                .err()
                                .map(|e| e.to_string())
                                .unwrap_or_else(|| text("mail-oauth-cancelled")),
                        );
                        return;
                    }
                };
                Gds::current().ui().open_url(flow.url().as_str());
                page.notice.set(text("mail-oauth-wait"));
                let prior = form.previous.get_value();
                let query = cancel.clone();
                page.mail.run_blocking(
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
                            Err(e) => page.notice.set(format!("{e:#}")),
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
                self.kind.set(s)
            });
        let busy = Signal::derive_local(move || page.busy.get());
        let prior = form
            .previous
            .get_value()
            .filter(|p| p.settings.oauth.is_some() && !p.credential.is_nil());
        AnyView::new(view! {column(class="mail-account-section-box"){
            text(class="mail-account-secondary"){{text("mail-oauth-intro")}}
            Select(value=provider){SelectTrigger(class="mail-account-select",label=text("mail-oauth-service")){SelectValue()}
                SelectContent{
                    SelectItem(value="google",text="Gmail / Google Workspace"){"Gmail / Google Workspace"}
                    SelectItem(value="graph",text="Exchange Online · Microsoft Graph"){"Exchange Online · Microsoft Graph"}
                    SelectItem(value="microsoft",text="Microsoft 365 / Outlook.com"){"Microsoft 365 / Outlook.com"}
                    SelectItem(value="custom",text=text("mail-oauth-custom")){{text("mail-oauth-custom")}}
                }
            }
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
            {field("mail-oauth-client",self.id,false)}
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
            {move||(!matches!(self.kind.get().as_str(),"microsoft"|"graph")).then(||field("mail-oauth-secret",self.secret,true))}
            {move||(self.kind.get()=="microsoft").then(||AnyView::new(view!{row(class="mail-accounts-actions"){
                {move||(self.tenant.get()!="organizations").then(||AnyView::new(view!{
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|Gds::current().ui().open_url("https://account.live.com/consent/Manage")){{text("mail-oauth-personal-permissions")}}
                }))}
                {move||(self.tenant.get()!="consumers").then(||AnyView::new(view!{
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|Gds::current().ui().open_url("https://myapplications.microsoft.com/")){{text("mail-oauth-work-permissions")}}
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
