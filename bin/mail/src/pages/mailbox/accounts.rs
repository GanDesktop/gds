//! Account selection and settings in the mailbox workspace.
mod form;
mod pop3;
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
        BannerTone, InlineBannerProps, TagProps, TagSize, ToggleSwitchProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::FieldLabelProps,
        icon::IconName,
        settings::{
            SettingActionsProps, SettingDescriptionProps, SettingLabelProps, SettingRowProps,
            SettingsColumnProps, SettingsPageProps,
        },
    },
};
use std::sync::Arc;
use uuid::Uuid;
use zgui::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Panel {
    List,
    Pop3,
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
    notice_error: RwSignal<bool>,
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
        notice_error: RwSignal::new(false),
    };
    page.reload();
    AnyView::new(view! {
        for panel in move || [page.panel.get()], key=|p:&Panel| *p {
            {{match panel {
                Panel::List => page.list(),
                Panel::Pop3 => pop3::view(page),
                Panel::New => form::view(page,None),
                Panel::Edit(id) => page.find(id).map(|p|form::view(page,Some(p))).unwrap_or_else(|| page.list()),
                Panel::Remove(id) => page.find(id).map(|p|page.removal(p)).unwrap_or_else(||page.list()),
            }}}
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
        self.notice_error.set(false);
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
        self.notice_error.set(false);
        self.notice.set(text("mail-account-working"));
        self.mail.tasks.run_blocking(name, work, move |result| {
            if self.busy.try_get_untracked() != Some(true) {
                return;
            }
            self.busy.set(false);
            self.notice.set(String::new());
            match result {
                Ok(v) => {
                    self.notice_error.set(false);
                    done(v);
                }
                Err(error) => {
                    self.notice_error.set(true);
                    self.notice.set(format!("{error:#}"));
                }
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
                if let Some(notice) = self.mail.profiles.take_notice() {
                    self.notice.set(notice);
                }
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
                    self.go(Panel::List);
                }
            },
        );
    }
    fn screen(
        self,
        title: String,
        back: Option<impl Fn() + 'static>,
        actions: Option<AnyView>,
        body: AnyView,
    ) -> AnyView {
        let hide_heading = back.is_none();
        AnyView::new(zgui::view::Scoped::new(move || {
            if let Some(back) = back {
                self.mail.workspace.register_account_back(move || {
                    if !self.busy.get_untracked() {
                        back();
                    }
                });
            }
            view! {
                SettingsPage(heading=Signal::stored_local(title), hide_heading=hide_heading) {
                    SettingsColumn {
                        {actions.map(|actions| AnyView::new(view! {
                            row(class="mail-accounts-actions mail-account-navigation") {{actions}}
                        }))}
                        {move || {
                            let message = self.notice.get();
                            (!message.is_empty()).then(|| AnyView::new(view! {
                                InlineBanner(
                                    tone = if self.busy.get() {
                                        BannerTone::Info
                                    } else if self.notice_error.get() {
                                        BannerTone::Error
                                    } else {
                                        BannerTone::Muted
                                    },
                                    compact = true,
                                    summary = message,
                                )
                            }))
                        }}
                        {body}
                    }
                }
            }
        }))
    }
    fn list(self) -> AnyView {
        let busy = Signal::derive_local(move || self.busy.get());
        let has_env = transport::incoming_configured() || transport::outgoing_configured();
        let env_current = self
            .mail
            .account
            .with_value(|a| matches!(a, Account::Environment));
        let env = Account::Environment;
        let active_label = self
            .mail
            .account
            .with_value(|a| a.identity())
            .unwrap_or_default();
        let add = AnyView::new(
            view! {Button(size=ButtonSize::Sm,icon=IconName::Plus,disabled=busy,on:click=move |_|self.go(Panel::New)){{text("mail-account-add")}}},
        );
        let body = AnyView::new(view! {column(class="mail-accounts-body"){
            {move||(!has_env && self.items.with(|p|p.is_empty()) && !self.busy.get()).then(||view!{
                text(class="mail-accounts-notice"){{text("mail-account-empty")}}
            })}
            {has_env.then(||AnyView::new(view!{SettingRow(class="mail-account-entry"){
                SettingLabel{
                    FieldLabel{{text("mail-account-environment")}}
                    SettingDescription{{env.sender_address().or_else(||env.identity()).unwrap_or_default()}}
                }
                SettingActions{
                    {if env_current{AnyView::new(view!{text(class="mail-account-current"){{text("mail-account-current")}}})}
                    else{AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|self.mail.profiles.activate(Account::Environment)){{text("mail-account-use")}}})}}
                }
            }}))}
            for p in move||self.items.get(),key=|p:&Profile|(p.id,p.revision){{{self.row(p)}}}
            Button(class="mail-account-option",size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::Archive,on:click=move |_|self.go(Panel::Pop3)){{text("mail-pop-title")}}
            {(!active_label.is_empty()).then(||AnyView::new(view!{column(class="mail-account-preferences"){
                text(class="gds-setting-group",a11y:role=Role::Heading){{gds::t_untracked!("mail-account-options-for",name=active_label)}}
                {self.mail.account.with_value(|a|a.sender_address().is_some()).then(||AnyView::new(view!{
                    Button(class="mail-account-option",variant=ButtonVariant::Ghost,icon=IconName::User,on:click=move |_|{
                        self.mail.close_subpage();self.mail.draft.manage_identities();
                    }){{text("mail-identities")}}
                }))}
                {self.mail.account.with_value(|a|a.has_incoming()).then(||AnyView::new(view!{
                    Button(class="mail-account-option",variant=ButtonVariant::Ghost,icon=IconName::Image,on:click=move |_|self.mail.privacy.show_settings()){{text("mail-image-privacy")}}
                }))}
            }}))}
        }});
        self.screen(text("mail-accounts-title"), None::<fn()>, Some(add), body)
    }

    fn row(self, p: Profile) -> AnyView {
        let id = p.id;
        let current = self.active(id);
        let enabled = p.enabled;
        let name = p.settings.name.clone();
        let provider = text(p.settings.service_kind().label_key());
        let address = p.settings.from.clone();
        let account = StoredValue::new_local(p);
        let busy = Signal::derive_local(move || self.busy.get());
        AnyView::new(view! {SettingRow(class="mail-account-entry"){
            SettingLabel{
                row(class="mail-account-title-line") {
                    FieldLabel {{name}}
                    Tag(pill = true, size = TagSize::Xs, outline = true) {{provider}}
                }
                SettingDescription {{address}}
            }
            SettingActions(class="mail-accounts-actions"){
                {if current{AnyView::new(view!{text(class="mail-account-current"){{text("mail-account-current")}}})}
                    else if enabled{AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|self.select(account.get_value())){{text("mail-account-use")}}})}
                    else{AnyView::new(view!{SettingDescription{{text("mail-account-disabled")}}})}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|self.go(Panel::Edit(id))){{text("mail-account-edit")}}
            }
        }})
    }

    fn management(self, p: Profile) -> AnyView {
        let enabled = p.enabled;
        let id = p.id;
        let busy = Signal::derive_local(move || self.busy.get());
        let account = StoredValue::new_local(p);
        AnyView::new(view! {column(class="mail-account-preferences"){
            text(class="gds-setting-group",a11y:role=Role::Heading){{text("mail-account-availability")}}
            row(class="mail-accounts-actions"){
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|self.enable(account.get_value())){{text(if enabled{"mail-account-disable"}else{"mail-account-enable"})}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|self.go(Panel::Remove(id))){{text("mail-account-remove")}}
            }
        }})
    }
    fn removal(self, p: Profile) -> AnyView {
        let label = gds::t!("mail-account-remove-title", name = p.settings.name.clone());
        let current = self.active(p.id);
        let clear = RwSignal::new_local(false);
        let busy = Signal::derive_local(move || self.busy.get());
        let id = p.id;
        let stored = StoredValue::new_local(p);
        let clear_label = NodeRef::new();
        let body = AnyView::new(view! {
            column(class="mail-accounts-body") {
                SettingDescription {{text("mail-account-remove-info")}}
                SettingRow {
                    SettingLabel {
                        FieldLabel(node_ref=clear_label) {{text("mail-account-remove-cache")}}
                    }
                    SettingActions {
                        ToggleSwitch(checked=clear, disabled=busy, labelled_by=Some(clear_label))
                    }
                }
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
        });
        self.screen(label, Some(move || self.go(Panel::Edit(id))), None, body)
    }
}
