use super::{Draft, Mailbox, text};
use crate::{
    entities::cloud::{Asset, Reference, Site},
    features::transport::cloud,
};
use anyhow::{Context, Result};
use ashpd::desktop::{ResponseError, file_chooser::SelectedFiles};
use gds::ui::{
    FormFieldProps,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
    field::{InputFieldProps, PasswordFieldProps},
};
use std::sync::{Arc, Mutex};
use uuid::Uuid;
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

#[derive(Clone, Copy)]
pub(super) struct Panel {
    open: RwSignal<bool, LocalStorage>,
    settings: RwSignal<bool>,
    history: RwSignal<bool>,
    busy: RwSignal<bool>,
    sites: RwSignal<Vec<Site>, LocalStorage>,
    assets: RwSignal<Vec<Asset>, LocalStorage>,
    selected: RwSignal<Option<Uuid>>,
    base: RwSignal<String, LocalStorage>,
    login: RwSignal<String, LocalStorage>,
    secret: RwSignal<String, LocalStorage>,
    expires: RwSignal<String, LocalStorage>,
    pass: RwSignal<String, LocalStorage>,
    notice: RwSignal<String>,
    current: RwSignal<Option<Uuid>>,
    progress: RwSignal<u64>,
    control: StoredValue<Arc<Mutex<Option<Arc<cloud::Control>>>>>,
}
impl Panel {
    pub(super) fn new() -> Self {
        let control = Arc::new(Mutex::new(None::<Arc<cloud::Control>>));
        let closing = Arc::clone(&control);
        zgui::reactive::on_cleanup_local(move || {
            if let Some(job) = closing.lock().unwrap_or_else(|e| e.into_inner()).take() {
                job.cancel();
            }
        });
        Self {
            open: RwSignal::new_local(false),
            settings: RwSignal::new(false),
            history: RwSignal::new(false),
            busy: RwSignal::new(false),
            sites: RwSignal::new_local(vec![]),
            assets: RwSignal::new_local(vec![]),
            selected: RwSignal::new(None),
            base: RwSignal::new_local(String::new()),
            login: RwSignal::new_local(String::new()),
            secret: RwSignal::new_local(String::new()),
            expires: RwSignal::new_local(
                (chrono::Local::now().date_naive() + chrono::Days::new(7)).to_string(),
            ),
            pass: RwSignal::new_local(String::new()),
            notice: RwSignal::new(String::new()),
            current: RwSignal::new(None),
            progress: RwSignal::new(0),
            control: StoredValue::new(control),
        }
    }
    fn reload(self, mail: Mailbox) {
        let a = mail.account.get_value();
        mail.tasks.run_blocking(
            "List cloud attachments",
            move || Ok((cloud::sites(&a)?, cloud::assets(&a)?)),
            move |r| match r {
                Ok((sites, assets)) => {
                    if sites.is_empty() {
                        self.settings.set(true);
                    }
                    if !sites
                        .iter()
                        .any(|s| Some(s.id) == self.selected.get_untracked())
                    {
                        self.selected.set(sites.first().map(|s| s.id));
                    }
                    self.sites.set(sites);
                    self.assets.set(assets);
                }
                Err(e) => self.notice.set(format!("{e:#}")),
            },
        );
    }
    pub(super) fn show(self, mail: Mailbox) {
        self.open.set(true);
        self.history.set(false);
        self.notice.set(String::new());
        self.reload(mail);
    }
    fn authorize(self, mail: Mailbox) {
        self.busy.set(true);
        let (base, login, pass) = (
            self.base.get_untracked(),
            self.login.get_untracked(),
            self.secret.get_untracked(),
        );
        self.secret.set(String::new());
        let a = mail.account.get_value();
        mail.tasks.run_blocking(
            "Authorize the selected Nextcloud service",
            move || cloud::authorize(&a, &base, &login, &pass),
            move |result| {
                self.busy.set(false);
                match result {
                    Ok(site) => {
                        self.selected.set(Some(site.id));
                        self.settings.set(false);
                        self.notice.set(text("mail-cloud-authorized"));
                        self.reload(mail);
                    }
                    Err(e) => self.notice.set(format!("{e:#}")),
                }
            },
        );
    }
    fn select(self, d: Draft, mail: Mailbox) {
        let Some(site) = self.sites.with_untracked(|sites| {
            sites
                .iter()
                .find(|s| Some(s.id) == self.selected.get_untracked())
                .cloned()
        }) else {
            return;
        };
        let id = d.local.active.get_untracked();
        let exp = self.expires.get_untracked();
        let protected = !self.pass.with_untracked(String::is_empty);
        let title = text("mail-cloud-add");
        mail.files.run(
            "Select a cloud attachment",
            async move {
                let picker = SelectedFiles::open_file()
                    .title(title.as_str())
                    .multiple(false)
                    .send()
                    .await?;
                match picker.response() {
                    Ok(files) => Ok(Some(
                        url::Url::parse(
                            files.uris().first().context("No file selected")?.as_str(),
                        )?
                        .to_file_path()
                        .map_err(|()| anyhow::anyhow!("Select a local file"))?,
                    )),
                    Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
                    Err(e) => Err(e.into()),
                }
            },
            move |path| {
                let Some(path) = path else { return };
                let a = mail.account.get_value();
                self.busy.set(true);
                mail.tasks.run_blocking(
                    "Prepare a cloud attachment",
                    move || cloud::add(&a, id, site.id, &path, &exp, protected),
                    move |r| {
                        self.busy.set(false);
                        match r {
                            Ok(reference) if d.local.active.get_untracked() == id => {
                                d.form.clouds.update(|list| list.push(reference));
                                d.edited();
                                self.reload(mail);
                            }
                            Ok(_) => self.notice.set(text("mail-cloud-draft-changed")),
                            Err(e) => self.notice.set(format!("{e:#}")),
                        }
                    },
                );
            },
        );
    }
    fn upload(self, d: Draft, mail: Mailbox, id: Uuid) {
        self.busy.set(true);
        self.current.set(Some(id));
        self.progress.set(0);
        self.notice.set(String::new());
        let c = Arc::new(cloud::Control::default());
        self.control
            .with_value(|v| *v.lock().unwrap_or_else(|e| e.into_inner()) = Some(c.clone()));
        let pw = self.pass.get_untracked();
        let a = mail.account.get_value();
        let (tx, mut rx) = tokio::sync::watch::channel(0);
        d.tasks.with_owner(|| {
            drop(zgui::task::spawn_local(async move {
                while rx.changed().await.is_ok() {
                    if self
                        .progress
                        .try_update(|v| *v = *rx.borrow_and_update())
                        .is_none()
                    {
                        break;
                    }
                }
            }))
        });
        mail.tasks.run_blocking(
            "Upload and verify Nextcloud share",
            move || {
                cloud::upload(&a, id, &pw, &c, |v| {
                    let _ = tx.send(v);
                })
            },
            move |r| {
                self.control
                    .with_value(|v| v.lock().unwrap_or_else(|e| e.into_inner()).take());
                self.busy.set(false);
                self.current.set(None);
                match r {
                    Ok(_) => {
                        self.pass.set(String::new());
                        self.notice.set(text("mail-cloud-ready"));
                    }
                    Err(e) => self.notice.set(format!("{e:#}")),
                }
                self.reload(mail);
            },
        );
    }
    fn revoke(self, mail: Mailbox, id: Uuid) {
        self.busy.set(true);
        let a = mail.account.get_value();
        mail.tasks.run_blocking(
            "Revoke the Nextcloud link",
            move || cloud::revoke(&a, id),
            move |r: Result<()>| {
                self.busy.set(false);
                self.notice.set(match r {
                    Ok(()) => text("mail-cloud-revoked"),
                    Err(e) => format!("{e:#}"),
                });
                self.reload(mail);
            },
        );
    }
    fn row(self, d: Draft, mail: Mailbox, r: Reference, asset: Option<Asset>) -> AnyView {
        let id = r.id;
        let draft = d
            .form
            .clouds
            .with_untracked(|v| v.iter().any(|v| v.id == id));
        let caption = format!(
            "{} · {}",
            r.name,
            super::super::document::format_bytes(r.size)
        );
        let summary = asset
            .as_ref()
            .map(|a| {
                format!(
                    "{} · {} · {}",
                    text(&format!("mail-cloud-state-{}", a.state)),
                    text(if a.protected {
                        "mail-cloud-password-scope"
                    } else {
                        "mail-cloud-public-scope"
                    }),
                    a.expires
                )
            })
            .unwrap_or_else(|| text("mail-cloud-missing"));
        let retryable = asset
            .as_ref()
            .is_some_and(|a| matches!(a.state.as_str(), "pending" | "failed" | "cancelled"));
        let federation = asset
            .as_ref()
            .and_then(|a| a.grant.as_ref())
            .is_some_and(|g| g.permissions == 17);
        let ready = asset.as_ref().is_some_and(|a| a.state == "ready");
        let managed = asset.is_some();
        let url = asset
            .as_ref()
            .and_then(|a| a.grant.as_ref().map(|g| g.url.clone()))
            .filter(|_| ready);
        AnyView::new(view! {column(class="mail-org-dialog-content"){
            text(class="mail-list-subject"){{caption}} text{{summary}}
            {federation.then(||AnyView::new(view!{text(class="mail-org-help"){{text("mail-cloud-federation")}}}))}
            {url.map(|v|AnyView::new(view!{text(class="mail-org-help"){{v}}}))}
            {move||(self.current.get()==Some(id)).then(||{let total=r.size;AnyView::new(view!{text(a11y:role=zgui::vocab::Role::Status){{move||format!("{} / {} B",self.progress.get(),total)}}})})}
            row(class="mail-org-controls"){
                {move||(retryable&&draft&&self.current.get()!=Some(id)).then(||AnyView::new(view!{Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||self.busy.get()||mail.offline.get()),on:click=move |_|self.upload(d,mail,id)){{text("mail-cloud-upload")}}}))}
                {move||(self.current.get()==Some(id)).then(||AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.control.with_value(|v|{if let Some(c)=v.lock().unwrap_or_else(|e|e.into_inner()).as_ref(){c.cancel();}})){{text("mail-cloud-cancel")}}}))}
                {managed.then(||AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()||mail.offline.get()),on:click=move |_|self.revoke(mail,id)){{text("mail-cloud-revoke")}}}))}
                {draft.then(||AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.busy.get()||d.sending.get()),on:click=move |_|{d.form.clouds.update(|v|v.retain(|r|r.id!=id));d.edited();}){{text("mail-cloud-detach")}}}))}
            }
        }})
    }
    pub(super) fn dialog(self, d: Draft, mail: Mailbox) -> AnyView {
        AnyView::new(
            view! {ModalDialog(open=self.open,size=DialogSize::Md){column(class="mail-folder-dialog"){
                DialogTitle{{text("mail-cloud-title")}}
                scroll(class="mail-folder-scroll"){column(class="mail-org-dialog-content"){
                    {move||self.assets.with(|items|items.iter().any(|a|!d.form.clouds.with(|refs|refs.iter().any(|r|r.id==a.reference.id)))).then(||AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.history.update(|v|*v = !*v)){{text("mail-cloud-history")}}}))}
                    {move||{let items=self.assets.get();let refs=d.form.clouds.get();let mut rows:Vec<_>=refs.iter().map(|r|self.row(d,mail,r.clone(),items.iter().find(|a|a.reference.id==r.id).cloned())).collect();
                        if self.history.get(){rows.extend(items.into_iter().filter(|a|!refs.iter().any(|r|r.id==a.reference.id)).map(|a|self.row(d,mail,a.reference.clone(),Some(a))));}rows}}
                    {move||if self.settings.get(){AnyView::new(view!{column(class="mail-org-dialog-content"){
                        text{{text("mail-cloud-consent")}}
                        {field("mail-cloud-server",self.base,false)} {field("mail-cloud-login",self.login,false)} {field("mail-cloud-app-pass",self.secret,true)}
                        Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||self.busy.get()||mail.offline.get()),on:click=move |_|self.authorize(mail)){{text("mail-cloud-authorize")}}
                    }})}else{AnyView::new(view!{column(class="mail-org-dialog-content"){
                        {move||self.sites.get().into_iter().map(|s|{let id=s.id;let name=format!("{} · {}",s.base,s.login);
                            AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,
                                disabled=Signal::derive_local(move||self.busy.get()||self.selected.get()==Some(id)),
                                on:click=move |_|self.selected.set(Some(id))){{name}}})
                        }).collect::<Vec<_>>()}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.busy.get()),on:click=move |_|self.settings.set(true)){{text("mail-cloud-change")}}
                    }})}}
                    {move||(!self.sites.with(Vec::is_empty)).then(||AnyView::new(view!{column(class="mail-org-dialog-content"){
                        {field("mail-cloud-expiry",self.expires,false)} {field("mail-cloud-share-pass",self.pass,true)}
                        text(class="mail-org-help"){{text("mail-cloud-policy")}}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()||d.sending.get()),on:click=move |_|self.select(d,mail)){{text("mail-cloud-add")}}
                    }}))}
                    text(a11y:role=zgui::vocab::Role::Status){{move||self.notice.get()}}
                }}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.open.set(false)){{text("mail-folder-done")}}
            }}},
        )
    }
}
fn field(key: &'static str, value: RwSignal<String, LocalStorage>, secure: bool) -> AnyView {
    let b = Binding::controlled(Signal::derive_local(move || value.get()), move |v| {
        value.set(v)
    });
    let input = NodeRef::new();
    let label_ref = NodeRef::new();
    let label = text(key);
    AnyView::new(view! {
        FormField(label = label.clone(), label_ref = label_ref, for_control = input) {
            {if secure {
                AnyView::new(view! {
                    PasswordField(
                        node_ref = input,
                        labelled_by = label_ref,
                        label = label,
                        value = b,
                        leading_icon = None,
                        compact = true,
                    )
                })
            } else {
                AnyView::new(view! {
                    InputField(
                        node_ref = input,
                        labelled_by = label_ref,
                        label = label,
                        value = b,
                        compact = true,
                    )
                })
            }}
        }
    })
}
