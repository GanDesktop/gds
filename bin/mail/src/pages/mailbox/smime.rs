//! Account-scoped S/MIME certificate enrollment, trust review and selection inside Settings.
use super::Mailbox;
use crate::entities::protection::Scheme;
use crate::features::{
    protection,
    smime::{self, Certificate},
};
use crate::widgets::field::LabeledInputProps;
use anyhow::{Context, Result};
use ashpd::desktop::{ResponseError, file_chooser::SelectedFiles};
use gds::{
    app::Gds,
    i18n::text_untracked as text,
    ui::{
        BannerTone, InlineBannerProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
    },
};
use std::{path::PathBuf, sync::Arc};
use zgui::prelude::*;

#[derive(Clone)]
enum Section {
    List,
    Import(&'static str),
    Detail(Certificate),
    Enroll,
}
#[derive(Clone, Copy)]
struct Page {
    scope: StoredValue<String, LocalStorage>,
    rows: RwSignal<Vec<Certificate>>,
    section: RwSignal<Section, LocalStorage>,
    busy: RwSignal<bool>,
    notice: RwSignal<String>,
    notice_error: RwSignal<bool>,
    address: RwSignal<String, LocalStorage>,
    password: RwSignal<String, LocalStorage>,
    filename: RwSignal<String>,
    preview: RwSignal<String>,
    review: StoredValue<Option<Arc<[u8]>>, LocalStorage>,
}
pub(super) fn show(mail: Mailbox) {
    mail.workspace.show_security(mail, Scheme::Smime);
}

pub(super) fn settings_view(mail: Mailbox) -> AnyView {
    let account = mail.account.get_value();
    let page = Page {
        scope: StoredValue::new_local(protection::scope(&account).unwrap_or_default()),
        rows: RwSignal::new(vec![]),
        section: RwSignal::new_local(Section::List),
        busy: RwSignal::new(false),
        notice: RwSignal::new(String::new()),
        notice_error: RwSignal::new(false),
        address: RwSignal::new_local(account.sender_address().unwrap_or_default()),
        password: RwSignal::new_local(String::new()),
        filename: RwSignal::new(String::new()),
        preview: RwSignal::new(String::new()),
        review: StoredValue::new_local(None),
    };
    page.reload();
    page.view()
}
impl Page {
    fn job<T: Send + 'static>(
        self,
        work: impl FnOnce(String) -> Result<T> + Send + 'static,
        done: impl FnOnce(T) + 'static,
    ) {
        if self.busy.get_untracked() {
            return;
        }
        let scope = self.scope.get_value();
        if scope.is_empty() {
            self.notice_error.set(true);
            self.notice.set(text("mail-smime-account"));
            return;
        }
        self.busy.set(true);
        self.notice_error.set(false);
        self.notice.set(String::new());
        let task = Gds::current()
            .tasks()
            .scope()
            .spawn_blocking_named("S/MIME certificate operation", move || work(scope));
        drop(zgui::task::spawn_local(async move {
            let result = task
                .await
                .map_err(|e| anyhow::anyhow!(e.to_string()))
                .and_then(|x| x);
            if self.busy.try_update(|b| *b = false).is_none() {
                return;
            }
            match result {
                Ok(v) => {
                    self.notice_error.set(false);
                    done(v);
                }
                Err(e) => {
                    self.notice_error.set(true);
                    self.notice.set(format!("{e:#}"));
                }
            }
        }));
    }
    fn reload(self) {
        self.job(|scope| smime::list(&scope), move |v| self.rows.set(v));
    }
    fn reset(self, section: Section) {
        self.review.set_value(None);
        self.filename.set(String::new());
        self.preview.set(String::new());
        self.password.set(String::new());
        self.notice_error.set(false);
        self.notice.set(String::new());
        self.section.set(section);
    }
    fn back(self) {
        self.reset(Section::List);
        self.reload();
    }
    fn choose(self, name: Option<&'static str>, done: impl FnOnce(PathBuf) + 'static) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        let title = text("mail-smime-file");
        drop(zgui::task::spawn_local(async move {
            let r: Result<Option<PathBuf>> = async {
                let req = if let Some(name) = name {
                    SelectedFiles::save_file()
                        .title(&*title)
                        .current_name(name)
                        .send()
                        .await?
                } else {
                    SelectedFiles::open_file().title(&*title).send().await?
                };
                match req.response() {
                    Ok(files) => Ok(Some(
                        url::Url::parse(files.uris().first().context("Select a file")?.as_str())?
                            .to_file_path()
                            .map_err(|()| anyhow::anyhow!("Select a local file"))?,
                    )),
                    Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
                    Err(e) => Err(e.into()),
                }
            }
            .await;
            if self.busy.try_update(|b| *b = false).is_none() {
                return;
            }
            match r {
                Ok(Some(p)) => done(p),
                Ok(None) => {}
                Err(e) => {
                    self.notice_error.set(true);
                    self.notice.set(format!("{e:#}"));
                }
            }
        }));
    }
    fn read(self, kind: &'static str) {
        self.choose(None, move |path| {
            let pass = self.password.get_untracked();
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            self.job(
                move |scope| {
                    let bytes: Arc<[u8]> = smime::read_file(&path)?.into();
                    let summary = smime::preview(&scope, kind, &bytes, &pass)?;
                    Ok((summary, bytes))
                },
                move |(summary, bytes)| {
                    self.filename.set(name);
                    self.preview.set(summary);
                    self.review.set_value(Some(bytes));
                },
            );
        });
    }
    fn apply(self, kind: &'static str) {
        let Some(bytes) = self.review.get_value() else {
            return;
        };
        let pass = self.password.get_untracked();
        self.job(
            move |scope| smime::import(&scope, kind, &bytes, &pass),
            move |_| self.back(),
        );
    }
    fn save(self, fp: Option<String>) {
        let address = self.address.get_untracked();
        let pass = self.password.get_untracked();
        let name = if fp.is_some() {
            "smime-identity.p12"
        } else {
            "mail-enrollment.csr"
        };
        self.choose(Some(name), move |path| {
            self.job(
                move |scope| {
                    let bytes = if let Some(fp) = fp {
                        smime::export(&scope, &fp, &pass)?
                    } else {
                        smime::request(&scope, &address)?
                    };
                    smime::save_new(&path, &bytes)?;
                    Ok(())
                },
                move |()| {
                    self.password.set(String::new());
                    self.notice.set(text("mail-smime-saved"));
                },
            )
        });
    }
    fn use_for(self, fp: String, address: String, purpose: &'static str) {
        self.job(
            move |scope| smime::select(&scope, &fp, &address, purpose),
            move |()| self.back(),
        );
    }
    fn page(self) -> AnyView {
        match self.section.get() {
            Section::List => {
                let rows = self.rows.get();
                AnyView::new(view! {column(class="mail-org-dialog-content"){
                    text(class="mail-org-help"){{text("mail-smime-intro")}}
                    {(!rows.is_empty()).then(|| AnyView::new(view! {
                        column(class="mail-tool-section") {
                            {rows.into_iter().map(|c|{let cap=format!("{} · {} · {}",c.subject,text(&format!("mail-smime-kind-{}",c.role)),text(&format!("mail-smime-{}",c.validity)));
                                AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,class="mail-org-option",disabled=Signal::derive_local(move||self.busy.get()),on:click=move |_|self.reset(Section::Detail(c.clone()))){{cap}}})}).collect::<Vec<_>>()}
                        }
                    }))}
                    row(class="mail-tool-actions"){
                        {["identity","contact","root","intermediate","issued","crl"].into_iter().map(|kind|button(text(&format!("mail-smime-add-{kind}")),move||self.reset(Section::Import(kind)),self.busy)).collect::<Vec<_>>()}
                        {button_variant(text("mail-smime-enroll"), ButtonVariant::Default, move||self.reset(Section::Enroll), self.busy)}
                    }
                }})
            }
            Section::Import(kind) => AnyView::new(view! {column(class="mail-org-dialog-content"){
                text(class="mail-list-subject"){{text(&format!("mail-smime-add-{kind}"))}}
                {if kind=="identity"{Some(input("mail-smime-password",self.password,true))}else{None}}
                row(class="mail-tool-actions"){
                    {button(text("mail-smime-file"),move||self.read(kind),self.busy)}
                }
                {move || (!self.filename.with(String::is_empty)).then(|| view!{text(class="mail-calendar-caption"){{move||self.filename.get()}}})}
                {move || (!self.preview.with(String::is_empty)).then(|| view!{text{{move||self.preview.get()}}})}
                {if kind=="root"{Some(AnyView::new(view!{text(class="mail-org-help"){{text("mail-smime-trust-notice")}}}))}else{None}}
                row(class="mail-tool-actions"){
                    {move||(!self.preview.with(String::is_empty)).then(||button_variant(text(if kind=="root"{"mail-smime-confirm-root"}else{"mail-smime-confirm-import"}), ButtonVariant::Default, move||self.apply(kind), self.busy))}
                    {button_variant(text("mail-smime-back"), ButtonVariant::Ghost, move||self.back(), self.busy)}
                }
            }}),
            Section::Enroll => AnyView::new(view! {column(class="mail-org-dialog-content"){
                text(class="mail-org-help"){{text("mail-smime-enroll-help")}}
                {input("mail-smime-address",self.address,false)}
                row(class="mail-tool-actions"){
                    {button_variant(text("mail-smime-save-request"), ButtonVariant::Default, move||self.save(None), self.busy)}
                    {button_variant(text("mail-smime-back"), ButtonVariant::Ghost, move||self.back(), self.busy)}
                }
            }}),
            Section::Detail(c) => {
                let fp = c.fingerprint.clone();
                let export = fp.clone();
                let subject = c.subject.clone();
                let detail = format!(
                    "{}\n{} · {}\nSHA-256 {}\n{}",
                    c.issuer,
                    c.not_before,
                    c.not_after,
                    fp,
                    c.selected.join(" · ")
                );
                let mut actions = vec![];
                for addr in &c.emails {
                    for (purpose, ok) in [
                        ("sign", c.sign && c.role == "personal"),
                        ("encrypt", c.encrypt),
                    ] {
                        if ok {
                            let f = fp.clone();
                            let a = addr.clone();
                            let cap =
                                format!("{} · {}", text(&format!("mail-smime-use-{purpose}")), a);
                            actions.push(button(
                                cap,
                                move || self.use_for(f.clone(), a.clone(), purpose),
                                self.busy,
                            ));
                        }
                    }
                }
                AnyView::new(
                    view! {column(class="mail-org-dialog-content"){text(class="mail-list-subject"){{subject}} text{{detail}}
                        {(!actions.is_empty()).then(|| AnyView::new(view!{row(class="mail-tool-actions"){{actions}}}))}
                        {(c.role=="personal").then(||AnyView::new(view!{column(class="mail-org-dialog-content"){{input("mail-smime-new-password",self.password,true)}
                            row(class="mail-tool-actions"){{button(text("mail-smime-export"),move||self.save(Some(export.clone())),self.busy)}}}}))}
                        row(class="mail-tool-actions"){
                            {(c.role=="root").then(||button_variant(text("mail-smime-distrust"), ButtonVariant::Destructive, move||{let id=fp.clone();self.job(move|s|smime::distrust(&s,&id),move|()|self.back())}, self.busy))}
                            {button_variant(text("mail-smime-back"), ButtonVariant::Ghost, move||self.back(), self.busy)}
                        }
                    }},
                )
            }
        }
    }
    fn view(self) -> AnyView {
        AnyView::new(view! {
            column(class = "mail-settings-embedded") {
                {move || {
                    let message = self.notice.get();
                    (!message.is_empty()).then(|| AnyView::new(view! {
                        InlineBanner(
                            tone = if self.notice_error.get() { BannerTone::Error } else { BannerTone::Muted },
                            compact = true,
                            summary = message,
                        )
                    }))
                }}
                {move || self.page()}
            }
        })
    }
}
fn button(caption: String, action: impl Fn() + 'static, busy: RwSignal<bool>) -> AnyView {
    button_variant(caption, ButtonVariant::Outline, action, busy)
}
fn button_variant(
    caption: String,
    variant: ButtonVariant,
    action: impl Fn() + 'static,
    busy: RwSignal<bool>,
) -> AnyView {
    AnyView::new(
        view! {Button(size=ButtonSize::Sm,variant=variant,disabled=Signal::derive_local(move||busy.get()),on:click=move |_|action()){{caption}}},
    )
}
fn input(key: &'static str, s: RwSignal<String, LocalStorage>, secure: bool) -> AnyView {
    AnyView::new(view! { LabeledInput(label=text(key), value=s, secure=secure) })
}
