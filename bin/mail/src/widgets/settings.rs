//! Settings categories and preference controls used by the Mail workspace.
mod controls;
pub(crate) use controls::{adjust, choice, entry};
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
    Appearance,
    Reading,
    Notifications,
    Accounts,
}

impl Category {
    pub(crate) const ALL: [Self; 4] = [
        Self::Appearance,
        Self::Reading,
        Self::Notifications,
        Self::Accounts,
    ];

    pub(crate) const fn label(self) -> &'static str {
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

pub(crate) fn navigation(
    current: RwSignal<Category, LocalStorage>,
    presentation: Signal<SidebarPresentation, LocalStorage>,
    select: impl Fn(Category) + Copy + 'static,
) -> AnyView {
    AnyView::new(view! {
        SettingsNavigation(
            presentation=presentation,
            label=text("mail-settings-title"),
        ) {
            {Category::ALL.map(|destination| AnyView::new(view! {
                SettingsCategory(
                    label=Signal::derive_local(move || i18n::text(destination.label())),
                    icon=destination.icon(),
                    selected=Signal::derive_local(move || current.get() == destination),
                    shortcut=Signal::derive_local(move || settings::category_shortcut(
                        current.get() as usize, destination as usize, Category::ALL.len(),
                    )),
                    on_click=UnsyncCallback::new(move |()| select(destination)),
                )
            })).into_iter().collect::<Vec<_>>()}
        }
    })
}
