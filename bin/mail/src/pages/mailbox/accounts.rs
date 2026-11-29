//! Account selection and settings in the mailbox workspace.
mod form;
use super::Mailbox;
use crate::{
    entities::accounts::Profile,
    features::{
        accounts,
        transport::{self, Account},
    },
};
use anyhow::Result;
use gds::{
    i18n::text_untracked as text,
    ui::{
        button::{ButtonProps, ButtonSize, ButtonVariant},
        page::PageTitleProps,
    },
};
use std::sync::Arc;
use uuid::Uuid;
use zgui::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Panel {
    List,
    New,
    Edit(Uuid),
    Remove(Uuid),
}

#[derive(Clone, Copy)]
struct Page {
    mail: Mailbox,
    panel: RwSignal<Panel>,
    items: RwSignal<Vec<Profile>, LocalStorage>,
    busy: RwSignal<bool>,
    notice: RwSignal<String>,
}

pub(super) fn view(mail: Mailbox) -> AnyView {
    let page = Page {
        mail,
        panel: RwSignal::new(if mail.profiles.new_account.get_untracked() {
            Panel::New
        } else {
            Panel::List
        }),
        items: RwSignal::new_local(Vec::new()),
        busy: RwSignal::new(false),
        notice: RwSignal::new(String::new()),
    };
    page.reload();
    let busy = Signal::derive_local(move || page.busy.get());
    AnyView::new(view! {
        column(class="mail-accounts-page") {
            column(class="mail-accounts-sheet") {
                row(class="mail-accounts-heading") {
                    PageTitle {{text("mail-accounts-title")}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,
                        on:click=move |_| page.mail.profiles.close()) {{text("mail-close")}}
                }
                {move || (!page.notice.get().is_empty()).then(|| view! {text(class="mail-accounts-notice") {{move || page.notice.get()}}})}
                for panel in move || [page.panel.get()], key=|p:&Panel| *p {
                    {{match panel {
                        Panel::List => page.list(),
                        Panel::New => form::view(page,None),
                        Panel::Edit(id) => page.find(id).map(|p|form::view(page,Some(p))).unwrap_or_else(|| page.list()),
                        Panel::Remove(id) => page.find(id).map(|p|page.removal(p)).unwrap_or_else(||page.list()),
                    }}}
                }
            }
        }
    })
}

impl Page {
    fn find(self, id: Uuid) -> Option<Profile> {
        self.items
            .with_untracked(|v| v.iter().find(|p| p.id == id).cloned())
    }
    fn go(self, panel: Panel) {
        self.notice.set(String::new());
        self.panel.set(panel);
    }
    fn task<T: Send + 'static>(
        self,
        name: &'static str,
        work: impl FnOnce() -> Result<T> + Send + 'static,
        done: impl FnOnce(T) + 'static,
    ) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.notice.set(text("mail-account-working"));
        self.mail.run_blocking(name, work, move |result| {
            if self.busy.try_get_untracked() != Some(true) {
                return;
            }
            self.busy.set(false);
            self.notice.set(String::new());
            match result {
                Ok(v) => done(v),
                Err(error) => self.notice.set(format!("{error:#}")),
            }
        });
    }
    fn reload(self) {
        self.task(
            "Read account profiles",
            || accounts::registry()?.list(),
            move |list| {
                self.items.set(list);
                self.mail.sync.accounts(self.mail);
            },
        );
    }
    fn active(self, id: Uuid) -> bool {
        self.mail
            .account
            .with_value(|a| matches!(a,Account::Saved(p) if p.id==id))
    }
    fn select(self, p: Profile) {
        self.task(
            "Select mail account",
            move || {
                accounts::registry()?.select(p.id)?;
                Ok(p)
            },
            move |p| self.mail.profiles.activate(Account::Saved(Arc::new(p))),
        );
    }
    fn enable(self, p: Profile) {
        let current = self.active(p.id);
        self.task(
            "Change account availability",
            move || {
                let updated = accounts::set_enabled(&p, !p.enabled)?;
                let fallback = if current && !updated.enabled {
                    Some(Account::start(None)?)
                } else {
                    None
                };
                Ok((updated, fallback))
            },
            move |(updated, fallback)| {
                self.mail.sync.accounts(self.mail);
                if let Some(a) = fallback {
                    self.mail.profiles.activate(a);
                } else {
                    self.items.update(|v| {
                        if let Some(item) = v.iter_mut().find(|p| p.id == updated.id) {
                            *item = updated;
                        }
                    });
                }
            },
        );
    }
    fn list(self) -> AnyView {
        let busy = Signal::derive_local(move || self.busy.get());
        let has_env = transport::incoming_configured() || transport::outgoing_configured();
        let env_current = self
            .mail
            .account
            .with_value(|a| matches!(a, Account::Environment));
        AnyView::new(view! {
            column(class="mail-accounts-body") {
                {self.mail.account.with_value(|a|a.sender_address().is_some()).then(||AnyView::new(view!{
                    Button(size=ButtonSize::Sm,class="mail-account-action",variant=ButtonVariant::Outline,on:click=move |_|{
                        self.mail.profiles.close(); self.mail.draft.manage_identities();
                    }) {{text("mail-identities")}}
                }))}
                {has_env.then(|| view! {
                    row(class="mail-account-entry") {
                        column(class="mail-account-identity") { text(class="mail-list-subject") {{text("mail-account-environment")}} }
                        {if env_current { AnyView::new(view!{ text(class="mail-status") {{text("mail-account-current")}} }) } else {
                            AnyView::new(view!{ Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|self.mail.profiles.activate(Account::Environment)) {{text("mail-account-use")}} })
                        }}
                    }
                })}
                for p in move || self.items.get(), key=|p:&Profile| (p.id,p.revision) {
                    {{self.row(p)}}
                }
                Button(size=ButtonSize::Sm,class="mail-account-action",disabled=busy,on:click=move |_|self.go(Panel::New)) {{text("mail-account-add")}}
            }
        })
    }
    fn row(self, p: Profile) -> AnyView {
        let id = p.id;
        let current = self.active(id);
        let enabled = p.enabled;
        let name = p.settings.name.clone();
        let from = p.settings.from.clone();
        let stored = StoredValue::new_local(p);
        let busy = Signal::derive_local(move || self.busy.get());
        AnyView::new(view! {
            column(class="mail-account-entry") {
                column(class="mail-account-identity") {
                    text(class="mail-list-subject") {{name}}
                    text(class="mail-status") {{from}}
                }
                row(class="mail-accounts-actions") {
                    {if current {AnyView::new(view!{text(class="mail-status") {{text("mail-account-current")}}})}
                    else if enabled { AnyView::new(view!{
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|self.select(stored.get_value())) {{text("mail-account-use")}}
                    }) } else {AnyView::new(view!{text(class="mail-status") {{text("mail-account-disabled")}}})} }
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|self.go(Panel::Edit(id))) {{text("mail-account-edit")}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|self.enable(stored.get_value())) {{text(if enabled {"mail-account-disable"}else{"mail-account-enable"})}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|self.go(Panel::Remove(id))) {{text("mail-account-remove")}}
                }
            }
        })
    }
    fn removal(self, p: Profile) -> AnyView {
        let label = gds::t!("mail-account-remove-title", name = p.settings.name.clone());
        let current = self.active(p.id);
        let clear = RwSignal::new(false);
        let busy = Signal::derive_local(move || self.busy.get());
        let stored = StoredValue::new_local(p);
        AnyView::new(view! {
            column(class="mail-accounts-body") {
                text(class="mail-account-section") {{label}}
                text {{text("mail-account-remove-info")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,toggled=Signal::derive_local(move ||clear.get()),disabled=busy,class="mail-account-action",
                    on:click=move |_|clear.update(|v| *v = !*v)) {{text("mail-account-remove-cache")}}
                row(class="mail-accounts-actions") {
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|self.go(Panel::List)) {{text("mail-file-cancel")}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Destructive,disabled=busy,on:click=move |_| {
                        let p=stored.get_value(); let clear=clear.get_untracked();
                        self.task("Remove mail account",move ||{accounts::remove_with_cache(&p,clear)?;if current {Ok(Some(Account::start(None)?))}else{Ok(None)}},move |next|{
                            if let Some(a)=next {self.mail.profiles.activate(a);}else{self.go(Panel::List);self.reload();}
                        });
                    }) {{text("mail-account-remove")}}
                }
            }
        })
    }
}
