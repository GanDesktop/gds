//! Account-specific CardDAV sources, previews of both conflict versions, and offline mutations.
use super::{Contacts, Mailbox, manager::binding, text};
use crate::{
    entities::contacts::dav::{Card, Change, Fields, Source},
    features::contacts::{self, carddav},
};
use anyhow::Result;
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::{InputFieldProps, TextareaFieldProps},
};
use std::sync::Arc;
use zgui::prelude::*;

#[derive(Clone)]
enum Screen {
    Sources,
    Add,
    Book(String),
    Credentials(Source),
    Forget(Source),
    Form(Source, Option<Arc<Card>>),
    Delete(Source, Arc<Card>),
}
#[derive(Clone, Copy)]
pub(super) struct Panel {
    screen: RwSignal<Screen, LocalStorage>,
    name: RwSignal<String>,
    url: RwSignal<String>,
    login: RwSignal<String>,
    password: RwSignal<String>,
    emails: RwSignal<String>,
    working: RwSignal<bool>,
}
impl Panel {
    pub fn new() -> Self {
        Self {
            screen: RwSignal::new_local(Screen::Sources),
            name: RwSignal::new(String::new()),
            url: RwSignal::new(String::new()),
            login: RwSignal::new(String::new()),
            password: RwSignal::new(String::new()),
            emails: RwSignal::new(String::new()),
            working: RwSignal::new(false),
        }
    }
    pub fn reset(self) {
        self.password.set(String::new());
        self.screen.set(Screen::Sources);
    }
    fn open(self, screen: Screen) {
        self.password.set(String::new());
        self.screen.set(screen)
    }
    fn run(
        self,
        c: Contacts,
        mail: Mailbox,
        work: impl FnOnce() -> Result<Screen> + Send + 'static,
    ) {
        if self.working.get_untracked() {
            return;
        }
        self.working.set(true);
        c.notice.set(String::new());
        mail.run_blocking("Update CardDAV address book", work, move |out| {
            if self.working.try_get_untracked().is_none() {
                return;
            }
            self.working.set(false);
            c.refresh(mail);
            match out {
                Ok(next) => self.open(next),
                Err(e) if matches!(carddav::http_status(&e), Some(401 | 403)) => {
                    c.notice.set(text("mail-dav-access-error"))
                }
                Err(e) => c.notice.set(format!("{e:#}")),
            }
        })
    }
    pub fn view(self, c: Contacts, mail: Mailbox) -> AnyView {
        AnyView::new(move || match self.screen.get() {
            Screen::Sources => self.sources(c),
            Screen::Add => self.connection(c, mail, None),
            Screen::Credentials(s) => self.connection(c, mail, Some(s)),
            Screen::Forget(s) => self.confirm_forget(c, mail, s),
            Screen::Book(id) => self.collection(c, mail, id),
            Screen::Form(s, card) => self.form(c, mail, s, card),
            Screen::Delete(s, card) => self.remove(c, mail, s, card),
        })
    }
    fn sources(self, c: Contacts) -> AnyView {
        let directories = c.directory.get();
        AnyView::new(view! {column(class="mail-contacts-inner"){
            Button(size=ButtonSize::Sm,on:click=move |_|{
                self.url.set(String::new());self.name.set(String::new());self.login.set(String::new());self.open(Screen::Add);
            }){{text("mail-dav-add")}}
            scroll(class="mail-contacts-scroll"){column{
                {directories.remote.iter().map(|(s,_)|{
                    let label=if s.blocked {format!("{} · {}",s.label,text("mail-dav-paused"))}else{s.label.clone()};
                    let id=s.id.clone();
                    AnyView::new(view!{Button(class="mail-contacts-row",variant=ButtonVariant::Ghost,size=ButtonSize::Sm,
                        on:click=move |_|{c.filter.set(String::new());self.open(Screen::Book(id.clone()))}){{label}}})
                }).collect::<Vec<_>>()}
            }}
        }})
    }
    fn back(self, screen: Screen) -> AnyView {
        AnyView::new(
            view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.open(screen.clone())){{text("mail-account-back")}}},
        )
    }
    fn connection(self, c: Contacts, mail: Mailbox, previous: Option<Source>) -> AnyView {
        let saved = previous.clone();
        let back = self.back(
            previous
                .as_ref()
                .map_or(Screen::Sources, |s| Screen::Book(s.id.clone())),
        );
        AnyView::new(view! {column(class="mail-contacts-inner"){
            {previous.map_or_else(||AnyView::new(view!{column(class="mail-contacts-inner"){
                {field("mail-contacts-name",self.name,false)}{field("mail-dav-url",self.url,false)}{field("mail-account-username",self.login,false)}
            }}),|s|AnyView::new(view!{text{{format!("{} · {}",s.label,s.login)}}}))}
            {field("mail-account-password",self.password,true)}
            row(class="mail-contacts-controls"){
                Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||self.working.get() || mail.offline.get()),on:click=move |_|{
                    let account=mail.account.get_value();let owner=contacts::scope(&account);let password=self.password.get_untracked();
                    let name=self.name.get_untracked();let url=self.url.get_untracked();let login=self.login.get_untracked();let saved=saved.clone();
                    self.run(c,mail,move||{
                        let network=|cmd:&mut std::process::Command|account.configure_network(cmd);
                        let id=if let Some(s)=saved{carddav::reconnect(&owner,&s.id,&password,&network)?;s.id}
                            else{carddav::add(&owner,&name,&url,&login,&password,&network)?};
                        Ok(Screen::Book(id))
                    })
                }){{text("mail-dav-connect")}}
                {back}
            }
        }})
    }
    fn confirm_forget(self, c: Contacts, mail: Mailbox, s: Source) -> AnyView {
        let back = self.back(Screen::Book(s.id.clone()));
        AnyView::new(
            view! {column(class="mail-contacts-inner"){text{{text("mail-dav-forget-hint")}}
                row(class="mail-contacts-controls"){
                    Button(size=ButtonSize::Sm,on:click=move |_|{let owner=contacts::scope(&mail.account.get_value());let id=s.id.clone();
                        self.run(c,mail,move||{carddav::forget(&owner,&id)?;Ok(Screen::Sources)})}){{text("mail-dav-forget")}}
                    {back}
                }
            }},
        )
    }
    fn collection(self, c: Contacts, mail: Mailbox, id: String) -> AnyView {
        let dir = c.directory.get();
        let Some((s, _)) = dir.remote.iter().find(|(s, _)| s.id == id) else {
            return self.sources(c);
        };
        let label = s.label.clone();
        let s = s.clone();
        let renew = s.clone();
        let forget = s.clone();
        let add = s.clone();
        let rows_id = id.clone();
        AnyView::new(view! {column(class="mail-contacts-inner"){
            row(class="mail-contacts-controls"){{self.back(Screen::Sources)} text{{label}}}
            {(s.blocked || s.read_only).then(||view!{text(a11y:role=Role::Status){{text(if s.blocked {"mail-dav-paused"}else{"mail-dav-readonly"})}}})}
            row(class="mail-contacts-controls"){
                Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||mail.offline.get()||s.blocked||self.working.get()),on:click=move |_|{
                    let account=mail.account.get_value();let id=id.clone(); self.run(c,mail,move||{
                        carddav::synchronize(&contacts::scope(&account),&id,&|cmd|account.configure_network(cmd))?;Ok(Screen::Book(id))
                    })
                }){{text("mail-dav-sync")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=s.read_only,on:click=move |_|self.open_form(add.clone(),None)){{text("mail-contacts-new-person")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.open(Screen::Credentials(renew.clone()))){{text("mail-dav-reconnect")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.open(Screen::Forget(forget.clone()))){{text("mail-dav-forget")}}
            }
            InputField(label=text("mail-contacts-search"),placeholder=text("mail-contacts-search"),compact=true,value=binding(c.filter))
            scroll(class="mail-contacts-scroll"){column{{move ||self.rows(c,&rows_id)}}}
        }})
    }
    fn rows(self, c: Contacts, id: &str) -> Vec<AnyView> {
        let dir = c.directory.get();
        let Some((s, cards)) = dir.remote.iter().find(|(s, _)| s.id == id) else {
            return vec![];
        };
        let term = c.filter.get().to_lowercase();
        let cap = c.limit.get();
        let mut visible = cards
            .iter()
            .filter(|card| {
                card.fields()
                    .or_else(|| card.server.as_ref().map(|r| &r.fields))
                    .is_some_and(|f| {
                        f.name.to_lowercase().contains(&term)
                            || f.emails.iter().any(|a| a.to_lowercase().contains(&term))
                    })
                    || card.conflict
            })
            .peekable();
        let mut rows=visible.by_ref().take(cap).map(|card|{
            let fields=card.fields().or_else(||card.server.as_ref().map(|r|&r.fields));
            let mut label=fields.map_or_else(||card.href.clone(),|f|format!("{} · {}",f.name,f.emails.join(", ")));
            if card.conflict{label.push_str(&format!(" · {}",text("mail-dav-conflict")))}
            else if card.pending.is_some(){label.push_str(&format!(" · {}",text("mail-dav-pending")))}
            let source=s.clone();let card=Arc::new(card.clone());
            AnyView::new(view!{Button(size=ButtonSize::Sm,class="mail-contacts-row",variant=ButtonVariant::Ghost,on:click=move |_|self.open_form(source.clone(),Some(card.clone()))){{label}}})
        }).collect::<Vec<_>>();
        let more = visible.peek().is_some();
        if more {
            rows.push(c.more());
        }
        rows
    }
    fn open_form(self, s: Source, card: Option<Arc<Card>>) {
        let fields = card.as_ref().and_then(|c| c.fields());
        self.name
            .set(fields.map_or_else(String::new, |f| f.name.clone()));
        self.emails
            .set(fields.map_or_else(String::new, |f| f.emails.join("\n")));
        self.open(Screen::Form(s, card))
    }
    fn form(self, c: Contacts, mail: Mailbox, s: Source, card: Option<Arc<Card>>) -> AnyView {
        let back = self.back(Screen::Book(s.id.clone()));
        let id = s.id.clone();
        let old = card.clone();
        let del = card.clone();
        let source = s.clone();
        let pending = card.as_ref().is_some_and(|r| r.pending.is_some());
        let conflict = card.as_ref().is_some_and(|r| r.conflict);
        let editable = !s.read_only
            && card
                .as_ref()
                .is_none_or(|r| r.server.as_ref().is_none_or(|s| s.editable))
            && !conflict;
        let known = card.as_ref().and_then(|r| r.server.as_ref());
        let server = contact_version("mail-dav-server", known.map(|r| &r.fields));
        let local = contact_version("mail-dav-local", card.as_ref().and_then(|r| r.fields()));
        AnyView::new(view! {column(class="mail-contacts-inner"){
            text{{s.label}}
            {if conflict{AnyView::new(view!{column(class="mail-contacts-inner"){
                text(class="mail-contacts-section-title"){{text("mail-dav-conflict")}}
                column(class="mail-contacts-comparison"){{server}{local}}
            }})}else if editable{AnyView::new(view!{column(class="mail-contacts-inner"){
                {field("mail-contacts-name",self.name,false)} text{{text("mail-contacts-emails")}}
                TextareaField(class="mail-contacts-emails",label=text("mail-contacts-emails"),value=binding(self.emails))
            }})}else{server}}
            row(class="mail-contacts-controls"){
                {editable.then(||AnyView::new(view!{Button(size=ButtonSize::Sm,on:click=move |_|{
                    let owner=contacts::scope(&mail.account.get_value());let id=id.clone();let old=old.clone();
                    let name=self.name.get_untracked();let emails=self.emails.get_untracked().lines().map(str::trim).filter(|v|!v.is_empty()).map(str::to_owned).collect::<Vec<_>>();
                    self.run(c,mail,move||{let f=Fields::checked(&name,&emails)?;
                        let edit=if let Some(r)=old.as_ref(){carddav::Edit::Change(&r.href,r.revision,Change::Save(f))}else{carddav::Edit::Create(f)};
                        carddav::edit(&owner,&id,edit)?;Ok(Screen::Book(id))})
                }){{text("mail-contacts-save")}}}))}
                {del.filter(|_|editable).map(|r|AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.open(Screen::Delete(source.clone(),r.clone()))){{text("mail-contacts-delete")}}}))}
                {card.filter(|_|pending).into_iter().flat_map(|r|{
                    [false,true].into_iter().filter(|&local|!local||conflict).map(|local|{
                        let id=s.id.clone();let r=r.clone();
                        AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|{
                            let owner=contacts::scope(&mail.account.get_value());let id=id.clone();let r=r.clone();
                            self.run(c,mail,move||{carddav::edit(&owner,&id,carddav::Edit::Resolve(&r.href,r.revision,local))?;Ok(Screen::Book(id))})
                        }){{text(if local{"mail-dav-keep-local"}else{"mail-dav-use-server"})}}})
                    }).collect::<Vec<_>>()
                }).collect::<Vec<_>>()}
                {back}
            }
        }})
    }
    fn remove(self, c: Contacts, mail: Mailbox, s: Source, card: Arc<Card>) -> AnyView {
        let back = self.back(Screen::Form(s.clone(), Some(card.clone())));
        AnyView::new(view! {row(class="mail-contacts-controls"){
            Button(size=ButtonSize::Sm,on:click=move |_|{
                let owner=contacts::scope(&mail.account.get_value());let card=card.clone();let id=s.id.clone();
                self.run(c,mail,move||{carddav::edit(&owner,&id,carddav::Edit::Change(&card.href,card.revision,Change::Delete))?;Ok(Screen::Book(id))})
            }){{text("mail-contacts-confirm-delete")}}{back}
        }})
    }
}
fn field(key: &'static str, value: RwSignal<String>, secure: bool) -> AnyView {
    AnyView::new(view! {column(class="mail-account-field"){
        text(class="mail-account-field-label"){{text(key)}}
        InputField(compact=true,label=text(key),value=binding(value),secure=Signal::derive_local(move||secure))
    }})
}

fn contact_version(key: &'static str, fields: Option<&Fields>) -> AnyView {
    let name = fields.map_or_else(|| text("mail-dav-deleted"), |f| f.name.clone());
    let addresses = fields
        .map(|f| f.emails.join(", "))
        .filter(|s| !s.is_empty());
    AnyView::new(view! {
        row(class="mail-contacts-version"){
            text(class="mail-contacts-version-label"){{text(key)}}
            column(class="mail-contacts-version-value"){
                text{{name}}
                {addresses.map(|list|view!{text(class="mail-contacts-version-address"){{list}}})}
            }
        }
    })
}
