//! Display and account notification preferences for the native mail workspace.
mod controls;
mod display;
mod notifications;
mod reading;
mod seen;
use super::{Mailbox, text};
use crate::features::workspace::{self as prefs, Change, Layout, Mode, Notice, Notices, Timing};
use gds::{
    i18n,
    ui::{
        IconName,
        settings::{self, SettingsCategoryProps, SettingsNavigationProps, SettingsPageProps},
        sidebar::SidebarPresentation,
    },
};
pub(super) use seen::Seen;
use zgui::prelude::*;
use zgui::view::Scoped;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Page {
    Appearance,
    Reading,
    Notifications,
    Accounts,
}

impl Page {
    const ALL: [Self; 4] = [
        Self::Appearance,
        Self::Reading,
        Self::Notifications,
        Self::Accounts,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "settings-appearance",
            Self::Reading => "mail-settings-reading",
            Self::Notifications => "mail-settings-notifications",
            Self::Accounts => "mail-accounts-title",
        }
    }

    const fn icon(self) -> IconName {
        match self {
            Self::Appearance => IconName::Palette,
            Self::Reading => IconName::BookOpen,
            Self::Notifications => IconName::MessageSquare,
            Self::Accounts => IconName::User,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Panel {
    display: display::Panel,
    pub(super) layout: RwSignal<Layout>,
    pub(super) can_split: Signal<bool, LocalStorage>,
    pub(super) split: Signal<bool, LocalStorage>,
    page: RwSignal<Page, LocalStorage>,
    previous: RwSignal<Option<Page>, LocalStorage>,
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
        let can_split = Signal::derive_local(move || width.get() >= 820.);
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
            page: RwSignal::new_local(Page::Appearance),
            previous: RwSignal::new_local(None),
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
                    mail.mode.set(p.mode);
                    mail.render_notice.set(None);
                }
                if matches!(c, Change::Zoom(_)) {
                    mail.zoom.set(p.zoom);
                }
                if matches!(c, Change::Split(_)) && !self.split.get_untracked() {
                    mail.showing_reader.set(false);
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
        match mail.location.get_untracked() {
            super::Location::Settings => {}
            super::Location::Help {
                from_settings: true,
            } => mail.back_from_subpage(),
            super::Location::Mailbox
            | super::Location::Help {
                from_settings: false,
            } => {
                self.refresh(mail);
                self.page.set(Page::Appearance);
                mail.open_subpage(super::Subpage::Settings);
            }
        }
    }

    pub(super) fn show_accounts(self, mail: Mailbox, new_account: bool) {
        self.refresh(mail);
        mail.profiles.new_account.set(new_account);
        let current = self.page.get_untracked();
        if mail.subpage() != Some(super::Subpage::Settings) {
            self.previous.set(None);
        } else if current != Page::Accounts {
            self.previous.set(Some(current));
        }
        self.page.set(Page::Accounts);
        mail.open_subpage(super::Subpage::Settings);
    }

    fn navigate(self, mail: Mailbox, next: Page) {
        let current = self.page.get_untracked();
        if current == next {
            return;
        }
        if next == Page::Accounts {
            self.previous.set(Some(current));
            mail.profiles.new_account.set(false);
        }
        self.page.set(next);
    }

    pub(super) fn back_from_accounts(self) -> bool {
        if self.page.get_untracked() == Page::Accounts
            && let Some(page) = self.previous.get_untracked()
        {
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
        AnyView::new(view! {
            SettingsNavigation(
                presentation=presentation,
                label=text("mail-settings-title"),
            ) {
                {Page::ALL.map(|destination| AnyView::new(view! {
                    SettingsCategory(
                        label=Signal::derive_local(move || i18n::text(destination.label())),
                        icon=destination.icon(),
                        selected=Signal::derive_local(move || self.page.get() == destination),
                        shortcut=Signal::derive_local(move || settings::category_shortcut(
                            self.page.get() as usize, destination as usize, Page::ALL.len(),
                        )),
                        on_click=UnsyncCallback::new(move |()| self.navigate(mail, destination)),
                    )
                })).into_iter().collect::<Vec<_>>()}
            }
        })
    }

    pub(super) fn content(self, mail: Mailbox) -> AnyView {
        zgui::view::install_stylesheet(
            "mail-workspace-settings",
            include_str!("workspace/settings.css"),
        );
        AnyView::new(view! {
            column(
                class="mail-settings-content",
                node_ref=self.focus,
                tabindex=Focus::Programmatic,
            ) {
                for selected in move || {
                    let page=self.page.get();
                    [(page, page == Page::Accounts && mail.profiles.new_account.get())]
                }, key=|item: &(Page,bool)| *item {
                    {Scoped::new(move || self.contents(mail,selected.0))}
                }
            }
        })
    }

    fn contents(self, mail: Mailbox, page: Page) -> AnyView {
        let fields = match page {
            Page::Appearance => self.display.view(),
            Page::Reading => self.reading(mail),
            Page::Notifications => self.notifications(mail),
            Page::Accounts => return super::accounts::view(mail),
        };
        AnyView::new(view! {
            SettingsPage(heading=Signal::derive_local(move || i18n::text(page.label()))) {
                {fields}
                {move || (!self.error.get().is_empty()).then(|| view! {
                    text(class="gds-setting-error", a11y:role=Role::Alert) {{move || self.error.get()}}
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
            &self.active_folder.get_untracked(),
            self.listing.order.get_untracked(),
        ) {
            self.status.set(e.to_string());
        }
    }
}
