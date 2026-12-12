//! Unified Settings sidebar directory with all categories and sub-sections in the left rail.
use gds::{
    i18n,
    i18n::text_untracked as text,
    ui::{
        IconName,
        settings::{self, SettingsCategoryProps, SettingsNavigationProps},
        sidebar::SidebarPresentation,
    },
};
use zgui::prelude::*;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Category {
    General,
    Appearance,
    Reading,
    Accounts,
    LocalRules,
    Sieve,
    Junk,
    OpenPgp,
    Smime,
    Storage,
    Backup,
    Diagnostics,
    Extensions,
}

impl Category {
    pub(crate) const ALL: [Self; 13] = [
        Self::General,
        Self::Appearance,
        Self::Reading,
        Self::Accounts,
        Self::LocalRules,
        Self::Sieve,
        Self::Junk,
        Self::OpenPgp,
        Self::Smime,
        Self::Storage,
        Self::Backup,
        Self::Diagnostics,
        Self::Extensions,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::General => "mail-settings-general",
            Self::Appearance => "settings-appearance",
            Self::Reading => "mail-settings-reading",
            Self::Accounts => "mail-accounts-title",
            Self::LocalRules => "mail-settings-tab-local-rules",
            Self::Sieve => "mail-settings-tab-sieve",
            Self::Junk => "mail-settings-tab-junk",
            Self::OpenPgp => "mail-crypto-keys",
            Self::Smime => "mail-crypto-certs",
            Self::Storage => "mail-settings-tab-storage",
            Self::Backup => "mail-settings-tab-backup",
            Self::Diagnostics => "mail-settings-tab-diagnostics",
            Self::Extensions => "mail-settings-extensions",
        }
    }

    pub(crate) const fn group(self) -> Option<&'static str> {
        match self {
            Self::LocalRules | Self::Sieve | Self::Junk => Some("mail-settings-rules"),
            Self::OpenPgp | Self::Smime => Some("mail-settings-security"),
            Self::Storage | Self::Backup | Self::Diagnostics => Some("mail-settings-storage"),
            _ => None,
        }
    }

    const fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings,
            Self::Appearance => IconName::Palette,
            Self::Reading => IconName::BookOpen,
            Self::Accounts => IconName::User,
            Self::LocalRules => IconName::ListFilter,
            Self::Sieve => IconName::Workflow,
            Self::Junk => IconName::CircleAlert,
            Self::OpenPgp => IconName::Shield,
            Self::Smime => IconName::Lock,
            Self::Storage => IconName::HardDrive,
            Self::Backup => IconName::ArchiveRestore,
            Self::Diagnostics => IconName::Activity,
            Self::Extensions => IconName::Plug,
        }
    }
}

pub(crate) fn navigation(
    current: RwSignal<Category, LocalStorage>,
    presentation: Signal<SidebarPresentation, LocalStorage>,
    select: impl Fn(Category) + Copy + 'static,
) -> AnyView {
    let collapsed = Signal::derive_local(move || presentation.get().is_collapsed());
    let mut entries = Vec::new();
    let mut active_group: Option<&'static str> = None;
    for destination in Category::ALL {
        let group = destination.group();
        if group != active_group {
            if let Some(group_key) = group {
                entries.push(AnyView::new(view! {
                    box(
                        class = "mail-settings-nav-group",
                        class:mail-hidden = move || collapsed.get(),
                    ) {
                        text(class = "mail-settings-nav-group-label") {{move || i18n::text(group_key)}}
                    }
                }));
            } else if active_group.is_some() {
                entries.push(AnyView::new(view! {
                    box(
                        class = "mail-settings-nav-divider",
                        class:mail-hidden = move || collapsed.get(),
                        a11y:hidden = true,
                    ) {}
                }));
            }
            active_group = group;
        }
        let is_sub = group.is_some();
        entries.push(AnyView::new(view! {
            box(
                class = "mail-settings-nav-item",
                style:padding-left = move || {
                    is_sub.then(|| format!("{:.1}px", presentation.get().interpolate(12.0, 0.0)))
                },
            ) {
                SettingsCategory(
                    label = Signal::derive_local(move || i18n::text(destination.label())),
                    icon = destination.icon(),
                    selected = Signal::derive_local(move || current.get() == destination),
                    shortcut = Signal::derive_local(move || settings::category_shortcut(
                        current.get() as usize,
                        destination as usize,
                        Category::ALL.len(),
                    )),
                    on_click = UnsyncCallback::new(move |()| select(destination)),
                )
            }
        }));
    }
    AnyView::new(view! {
        SettingsNavigation(
            presentation = presentation,
            label = text("mail-settings-title"),
        ) {
            {entries}
        }
    })
}
