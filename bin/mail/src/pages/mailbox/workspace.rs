//! Unified Settings Center and workspace display preferences for GDS Mail.
use crate::entities::{extensions::Headers, protection::Scheme};
use crate::widgets::settings as controls;
pub(super) use crate::widgets::settings::Category as Page;
mod display;
mod notifications;
mod reading;
mod seen;
use super::{Mailbox, text};
use crate::features::workspace::{self as prefs, Change, Layout, Mode, Notice, Notices, Timing};
use gds::{
    i18n,
    ui::{
        settings::{self, SettingsPageProps},
        sidebar::SidebarPresentation,
    },
};
pub(super) use seen::Seen;
use std::rc::Rc;
use zgui::prelude::*;
use zgui::view::Scoped;

type AccountBack = Rc<dyn Fn()>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum RulesTab {
    Local,
    Sieve,
    Junk,
}

#[derive(Clone, Copy)]
pub(super) struct Panel {
    display: display::Panel,
    pub(super) layout: RwSignal<Layout>,
    pub(super) can_split: Signal<bool, LocalStorage>,
    pub(super) split: Signal<bool, LocalStorage>,
    page: RwSignal<Page, LocalStorage>,
    extension_headers: RwSignal<Option<Headers>, LocalStorage>,
    previous: RwSignal<Option<Page>, LocalStorage>,
    account_back: StoredValue<Vec<AccountBack>, LocalStorage>,
    focus: NodeRef,
    notices: RwSignal<Notices>,
    error: RwSignal<String>,
    seconds: RwSignal<String, LocalStorage>,
}

impl Panel {
    pub(super) fn new(
        width: Signal<f32, LocalStorage>,
        display: prefs::display::Preferences,
    ) -> Self {
        let saved = prefs::layout();
        let error = saved
            .as_ref()
            .err()
            .map(ToString::to_string)
            .unwrap_or_default();
        let layout = saved.unwrap_or_default();
        let can_split = Signal::derive_local(move || width.get() >= 860.);
        let layout = RwSignal::new(layout);
        let split = Signal::derive_local(move || {
            can_split.get()
                && layout
                    .get()
                    .split
                    .unwrap_or_else(|| width.get() >= gds::ui::window::WIDE_WIDTH)
        });
        Self {
            display: display::Panel::new(display),
            layout,
            can_split,
            split,
            page: RwSignal::new_local(Page::General),
            extension_headers: RwSignal::new_local(None),
            previous: RwSignal::new_local(None),
            account_back: StoredValue::new_local(Vec::new()),
            focus: NodeRef::new(),
            notices: RwSignal::new(Default::default()),
            error: RwSignal::new(error),
            seconds: RwSignal::new_local(layout.get_untracked().seconds.to_string()),
        }
    }

    pub(super) fn flex(self, subject: bool) -> Option<String> {
        let p = self.layout.get();
        (self.can_split.get() && !self.split.get())
            .then(|| format!("{} 1 0%", if subject { p.subject } else { 100 - p.subject }))
    }

    pub(super) fn date_width(self) -> Option<String> {
        let p = self.layout.get();
        (self.can_split.get() && !self.split.get()).then(|| {
            let display = self.display.prefs.current();
            let width = if display.dates == gds::ui::time::Format::Absolute {
                let minimum = f32::from(display.font_size)
                    * if matches!(
                        display.region.unwrap_or_else(|| display.language()),
                        gds::i18n::Language::English
                    ) {
                        10.75
                    } else {
                        9.
                    };
                f32::from(p.date).max(minimum)
            } else {
                f32::from(p.date)
            };
            format!("{width}px")
        })
    }

    pub(super) fn panel_size(self, mail: Mailbox, first: f64) {
        let n = first.round() as u16;
        if (32..=56).contains(&n) && n != self.layout.get_untracked().pane {
            self.change(mail, Change::Pane(n));
        }
    }

    pub(super) fn change(self, mail: Mailbox, c: Change) {
        match prefs::update(c) {
            Ok(p) => {
                self.layout.set(p);
                self.error.set(String::new());
                if matches!(c, Change::Mode(_)) {
                    mail.reader.mode.set(p.mode);
                    mail.reader.render_notice.set(None);
                }
                if matches!(c, Change::Zoom(_)) {
                    mail.reader.zoom.set(p.zoom);
                }
                if matches!(c, Change::DarkPaperSheet(_)) {
                    mail.reader.dark_paper_sheet.set(p.dark_paper_sheet);
                }
                if matches!(c, Change::Split(_)) && !self.split.get_untracked() {
                    mail.reader.showing_reader.set(false);
                    mail.restore_list();
                }
            }
            Err(e) => {
                self.error.set(e.to_string());
                mail.status.set(e.to_string());
            }
        }
    }

    fn refresh(self, mail: Mailbox) {
        self.error.set(String::new());
        match prefs::layout() {
            Ok(l) => {
                self.layout.set(l);
                self.seconds.set(l.seconds.to_string());
            }
            Err(e) => self.error.set(e.to_string()),
        }
        if let Ok(k) = mail.account.with_value(|a| a.incoming_key()) {
            match prefs::notices(&k) {
                Ok(n) => self.notices.set(n),
                Err(e) => self.error.set(e.to_string()),
            }
        }
        self.display.refresh();
    }

    pub(super) fn show(self, mail: Mailbox) {
        let settings = super::Subpage::Settings;
        if mail.subpage_untracked() == Some(settings) {
            return;
        }
        if !mail.location.contains_untracked(settings) {
            self.refresh(mail);
            self.page.set(Page::General);
        }
        mail.open_subpage(settings);
    }

    pub(super) fn show_accounts(self, mail: Mailbox, new_account: bool) {
        self.refresh(mail);
        mail.profiles.new_account.set(new_account);
        let current = self.page.get_untracked();
        if mail.subpage_untracked() != Some(super::Subpage::Settings) {
            self.previous.set(None);
        } else if current != Page::Accounts {
            self.previous.set(Some(current));
        }
        self.page.set(Page::Accounts);
        mail.open_subpage(super::Subpage::Settings);
    }

    pub(super) fn show_page(self, mail: Mailbox, target: Page) {
        self.refresh(mail);
        self.page.set(target);
        mail.open_subpage(super::Subpage::Settings);
    }

    pub(super) fn show_security(self, mail: Mailbox, scheme: Scheme) {
        self.show_page(
            mail,
            match scheme {
                Scheme::OpenPgp => Page::OpenPgp,
                Scheme::Smime => Page::Smime,
            },
        );
    }

    pub(super) fn show_storage_diagnostics(self, mail: Mailbox) {
        self.show_page(mail, Page::Diagnostics);
    }

    pub(super) fn show_extensions(self, mail: Mailbox, selected: Option<Headers>) {
        self.extension_headers.set(selected);
        self.show_page(mail, Page::Extensions);
    }

    fn navigate(self, mail: Mailbox, next: Page) {
        let current = self.page.get_untracked();
        if current == next {
            return;
        }
        if next == Page::Accounts {
            mail.profiles.new_account.set(false);
        }
        self.previous.set(None);
        self.page.set(next);
    }

    /// A provider confirmation covers its form without unmounting it.
    pub(super) fn register_account_back(self, back: impl Fn() + 'static) {
        let back: AccountBack = Rc::new(back);
        self.account_back
            .update_value(|stack| stack.push(back.clone()));
        zgui::reactive::on_cleanup_local(move || {
            self.account_back.try_update_value(|stack| {
                stack.retain(|entry| !Rc::ptr_eq(entry, &back));
            });
        });
    }

    pub(super) fn back_from_accounts(self) -> bool {
        if self.page.get_untracked() != Page::Accounts {
            return false;
        }
        if let Some(back) = self.account_back.with_value(|stack| stack.last().cloned()) {
            back();
            return true;
        }
        if let Some(page) = self.previous.get_untracked() {
            self.page.set(page);
            return true;
        }
        false
    }

    pub(super) fn cycle(self, mail: Mailbox, previous: bool) {
        let current = self.page.get_untracked() as usize;
        let destination = Page::ALL[settings::adjacent_page(current, Page::ALL.len(), previous)];
        self.navigate(mail, destination);
        self.focus.focus();
    }

    pub(super) fn navigation(
        self,
        mail: Mailbox,
        presentation: Signal<SidebarPresentation, LocalStorage>,
    ) -> AnyView {
        controls::navigation(self.page, presentation, move |next| {
            self.navigate(mail, next)
        })
    }

    pub(super) fn toolbar_title(self) -> Signal<String, LocalStorage> {
        Signal::derive_local(move || {
            let page = self.page.get();
            match page.group() {
                Some(group) => format!(
                    "{} › {} › {}",
                    i18n::text("mail-settings-title"),
                    i18n::text(group),
                    i18n::text(page.label())
                ),
                None => format!(
                    "{} › {}",
                    i18n::text("mail-settings-title"),
                    i18n::text(page.label())
                ),
            }
        })
    }

    pub(super) fn content(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            column(
                class = "mail-settings-content",
                node_ref = self.focus,
                tabindex = Focus::Programmatic,
            ) {
                for selected in move || {
                    let page = self.page.get();
                    [(page, page == Page::Accounts && mail.profiles.new_account.get())]
                }, key = |item: &(Page, bool)| *item {
                    {Scoped::new(move || self.contents(mail, selected.0))}
                }
            }
        })
    }

    fn contents(self, mail: Mailbox, page: Page) -> AnyView {
        let fields = match page {
            Page::General => AnyView::new(view! {
                column(class = "gds-setting-form") {
                    {self.display.general_view(self.focus)}
                    {self.notifications_section(mail)}
                }
            }),
            Page::Appearance => self.display.appearance_view(self.focus),
            Page::Reading => self.reading(mail),
            Page::Accounts => return super::accounts::view(mail),
            Page::LocalRules => mail.organize.embedded_rules(mail, RulesTab::Local),
            Page::Sieve => mail.organize.embedded_rules(mail, RulesTab::Sieve),
            Page::Junk => mail.organize.embedded_rules(mail, RulesTab::Junk),
            Page::OpenPgp => super::openpgp::settings_view(mail),
            Page::Smime => super::smime::settings_view(mail),
            Page::Storage => mail.storage.embedded_storage(mail),
            Page::Backup => mail.storage.embedded_backup(mail),
            Page::Diagnostics => mail.diagnostics.embedded_view(
                move |export| mail.files.save(export),
                move |checks| mail.guide.troubleshoot(mail, checks),
                move || mail.privacy.show_settings(),
            ),
            Page::Extensions => {
                super::extensions::settings_view(mail, self.extension_headers.get_untracked())
            }
        };
        AnyView::new(view! {
            SettingsPage(
                heading = Signal::derive_local(move || i18n::text(page.label())),
                hide_heading = true,
            ) {
                {fields}
                {move || (!self.error.get().is_empty()).then(|| view! {
                    text(class = "gds-setting-error", a11y:role = Role::Alert) {{move || self.error.get()}}
                })}
            }
        })
    }
}

impl Mailbox {
    fn settings_key(self) -> String {
        self.account
            .with_value(|a| a.incoming_key())
            .unwrap_or_else(|_| "local-files".into())
    }

    pub(super) fn restore_order(self, folder: &str) {
        match prefs::order(&self.settings_key(), folder) {
            Ok(v) => self.listing.order.set(v),
            Err(e) => self.status.set(e.to_string()),
        }
    }

    pub(super) fn save_order(self) {
        if let Err(e) = prefs::set_order(
            &self.settings_key(),
            &self.folder.active.get_untracked(),
            self.listing.order.get_untracked(),
        ) {
            self.status.set(e.to_string());
        }
    }
}
