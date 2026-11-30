use super::{Mailbox, document::FileActions};
use crate::{
    features::{openpgp, protection, transport::Account},
    shared::transfer::Export,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gds::{
    app::Gds,
    i18n::text_untracked as text,
    ui::{
        FrameProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::InputFieldProps,
    },
};
use serde_json::{Value, json};
use std::{io::Read, path::PathBuf};
use zgui::prelude::*;
#[derive(Clone, Copy)]
struct Panel {
    account: StoredValue<Account, LocalStorage>,
    files: FileActions,
    data: RwSignal<Value>,
    status: RwSignal<String>,
    busy: RwSignal<bool>,
    email: RwSignal<String, LocalStorage>,
    fp: RwSignal<String, LocalStorage>,
    path: RwSignal<String, LocalStorage>,
    password: RwSignal<String, LocalStorage>,
    confirm: RwSignal<bool>,
}
pub(super) fn show(mail: Mailbox) {
    let account = mail.account.get_value();
    if let Some(windows) = try_use_windows() {
        windows.open(
            gds::ui::window::workspace_options(text("mail-crypto-keys"), None),
            move || {
                let status = RwSignal::new(String::new());
                let p = Panel {
                    account: StoredValue::new_local(account.clone()),
                    files: FileActions::new(status),
                    data: RwSignal::new(Value::Null),
                    status,
                    busy: RwSignal::new(false),
                    email: RwSignal::new_local(String::new()),
                    fp: RwSignal::new_local(String::new()),
                    path: RwSignal::new_local(String::new()),
                    password: RwSignal::new_local(String::new()),
                    confirm: RwSignal::new(false),
                };
                p.action("list", None);
                AnyView::new(view! {Frame(without_sidebar=true){{p.view()}}})
            },
        );
    }
}
fn load_file(path: PathBuf) -> Result<Vec<u8>> {
    let f = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    f.take(8 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 8 * 1024 * 1024, "Key file exceeds 8 MiB");
    Ok(bytes)
}
impl Panel {
    fn action(self, op: &'static str, kind: Option<&'static str>) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.status.set(text("mail-crypto-checking"));
        self.confirm.set(false);
        let a = self.account.get_value();
        let mail = self.email.get_untracked();
        let fp = self.fp.get_untracked();
        let path = PathBuf::from(self.path.get_untracked());
        let password = self.password.get_untracked();
        self.password.set(String::new());
        let task=Gds::current().tasks().scope().spawn_blocking_named("Manage OpenPGP keys",move||->Result<_>{
            let scope=protection::scope(&a)?;let mut req=json!({"action":op,"email":mail,"fingerprint":fp,"kind":kind,"password":password});
            if matches!(op,"import"|"restore"){req["data"]=json!(STANDARD.encode(load_file(path)?));}
            let data=openpgp::run(&scope,req)?;
            let file=if matches!(op,"export"|"backup"){Some(Export{name:format!("{fp}.{}",if op=="export"{"asc"}else{"backup.gpg"}),bytes:STANDARD.decode(data.as_str().context("Missing key bytes")?)?.into()})}else{None};
            let listing=if op=="list"{data}else{openpgp::run(&scope,json!({"action":"list"}))?};Ok((listing,file))
        });
        drop(zgui::task::spawn_local(async move {
            let r = task
                .await
                .map_err(|e| e.to_string())
                .and_then(|v| v.map_err(|e| e.to_string()));
            if self.busy.try_get_untracked().is_none() {
                return;
            }
            self.busy.set(false);
            match r {
                Ok((listing, file)) => {
                    self.status.set(String::new());
                    self.data.set(listing);
                    if let Some(f) = file {
                        self.files.save(f);
                    }
                }
                Err(e) => self.status.set(e),
            }
        }));
    }
    fn button(self, label: &'static str, click: impl Fn() + 'static) -> AnyView {
        AnyView::new(
            view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()),on:click=move|_|click()){{text(label)}}},
        )
    }
    fn field(
        self,
        label: &'static str,
        value: RwSignal<String, LocalStorage>,
        secure: bool,
    ) -> AnyView {
        AnyView::new(
            view! {column(class="mail-caldav-field"){text(class="mail-calendar-caption"){{text(label)}}InputField(label=text(label),value=value,secure=Signal::stored_local(secure),compact=true){}}},
        )
    }
    fn choose(self) {
        let title = text("mail-crypto-keyfile");
        let p = self.path;
        drop(zgui::task::spawn_local(async move {
            let Ok(request) = ashpd::desktop::file_chooser::SelectedFiles::open_file()
                .title(title.as_str())
                .multiple(false)
                .send()
                .await
            else {
                return;
            };
            if let Ok(result) = request.response()
                && let Some(uri) = result.uris().first()
                && let Ok(url) = url::Url::parse(uri.as_str())
                && let Ok(path) = url.to_file_path()
            {
                p.try_set(path.to_string_lossy().into_owned());
            }
        }));
    }
    fn view(self) -> AnyView {
        let win = try_use_window();
        AnyView::new(view! {column(class="mail-agenda"){
            row(class="mail-agenda-bar"){text(class="mail-agenda-title"){{text("mail-crypto-keys")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move|_|{if let Some(w)=&win{w.close()}}){{text("mail-close")}}
            }
            text(a11y:role=Role::Status,class="mail-search-status"){{move||self.status.get()}}
            scroll(class="mail-agenda-rows"){column(class="mail-agenda-row"){
                text(class="mail-calendar-caption"){{text("mail-crypto-pin-hint")}}
                {self.field("mail-crypto-email",self.email,false)}{self.field("mail-crypto-fingerprint",self.fp,false)}
                row(class="mail-calendar-tools"){
                    {self.button("mail-crypto-own",move||self.action("bind",Some("own")))}
                    {self.button("mail-crypto-trust",move||self.action("bind",Some("contact")))}
                    {self.button("mail-crypto-untrust",move||self.action("unbind",Some("contact")))}
                }
                {move||self.data.with(|v|v["bindings"].as_array().into_iter().flatten().map(|b|{
                    let email=b["email"].as_str().unwrap_or_default();let fp=b["fingerprint"].as_str().unwrap_or_default();
                    AnyView::new(view!{text(class="mail-calendar-caption"){{format!("{} · {email} · {fp}",text(if b["kind"]=="own"{"mail-crypto-own"}else{"mail-crypto-trust"}))}}})
                }).collect::<Vec<_>>())}
                {self.field("mail-crypto-password",self.password,true)}
                row(class="mail-calendar-tools"){
                    {self.button("mail-crypto-generate",move||self.action("generate",None))}
                    {self.button("mail-crypto-export",move||self.action("export",None))}
                    {self.button("mail-crypto-backup",move||self.action("backup",None))}
                    {self.button("mail-crypto-revoke",move||self.confirm.set(true))}
                }
                {move||self.confirm.get().then(||AnyView::new(view!{row(class="mail-calendar-tools"){
                    text{{text("mail-crypto-revoke-warning")}}
                    {self.button("mail-crypto-confirm",move||self.action("revoke",None))}
                    {self.button("mail-file-cancel",move||self.confirm.set(false))}
                }}))}
                {self.field("mail-crypto-keyfile",self.path,false)}
                row(class="mail-calendar-tools"){
                    {self.button("mail-crypto-choose",move||self.choose())}
                    {self.button("mail-crypto-import",move||self.action("import",None))}
                    {self.button("mail-crypto-restore",move||self.action("restore",None))}
                }
                {move||self.data.with(|v|v["keys"].as_array().into_iter().flatten().map(|k|{
                    let fp=k["fingerprint"].as_str().unwrap_or_default().to_owned();let f=fp.clone();let emails=k["addresses"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
                    let state=text(match k["status"].as_str(){Some("expired")=>"mail-crypto-expired",Some("revoked")=>"mail-crypto-revoked",_=>"mail-crypto-key-present"});
                    AnyView::new(view!{Button(variant=ButtonVariant::Ghost,size=ButtonSize::Sm,on:click=move|_|{self.fp.set(f.clone());self.confirm.set(false);}){{format!("{emails} · {state} · {fp}")}}})
                }).collect::<Vec<_>>())}
            }}
            {self.files.confirmation()}
        }})
    }
}
