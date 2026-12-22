//! Calendar Preferences subpage built on GDS SettingsNavigation, SettingsPage, and AppearanceEditor.

mod calendar_tab;
mod storage_tab;

use gds::{
    i18n,
    ui::{
        IconName, keytips,
        settings::{
            self, SettingsCategoryProps, SettingsNavigationProps, SettingsPageProps,
            appearance::{AppearanceEditor, Themes},
        },
        sidebar::SidebarPresentation,
    },
};
use zgui::{include_css, prelude::*, reactive::UnsyncCallback, view::install_stylesheet};
use zgui_ui_primitives::Binding;

use crate::features::workspace_state::{
    CalendarController, CalendarPreferences, SettingsCategory as SettingsTab,
};

const SHEET: &str = "gds-calendar-settings";
const CSS: &str = include_css!("settings.css");

impl SettingsTab {
    const ALL: [Self; 3] = [Self::Appearance, Self::Calendar, Self::Storage];

    const fn index(self) -> usize {
        match self {
            Self::Appearance => 0,
            Self::Calendar => 1,
            Self::Storage => 2,
        }
    }

    const fn label_id(self) -> &'static str {
        match self {
            Self::Appearance => "cal-settings-appearance",
            Self::Calendar => "cal-settings-calendar",
            Self::Storage => "cal-settings-storage",
        }
    }

    const fn icon(self) -> IconName {
        match self {
            Self::Appearance => IconName::Palette,
            Self::Calendar => IconName::Calendar,
            Self::Storage => IconName::HardDrive,
        }
    }

    fn adjacent(self, previous: bool) -> Self {
        Self::ALL[settings::adjacent_page(self.index(), Self::ALL.len(), previous)]
    }
}

#[derive(Clone)]
pub struct SettingsView {
    controller: CalendarController,
    page: RwSignal<SettingsTab, LocalStorage>,
    focus: NodeRef,
    themes: Themes,
}

impl SettingsView {
    pub fn new(controller: CalendarController) -> Self {
        let themes = Themes::new(&controller.prefs.snapshot().appearance.source);
        Self {
            controller,
            page: controller.settings_tab,
            focus: NodeRef::new(),
            themes,
        }
    }

    pub(super) fn binding<T: Clone + PartialEq + 'static>(
        &self,
        get: fn(&CalendarPreferences) -> T,
        set: fn(&mut CalendarPreferences, T),
    ) -> Binding<T> {
        let state = self.controller.prefs.signal();
        let ctrl = self.controller;
        let themes = self.themes.clone();
        Binding::controlled(
            Signal::derive_local(move || state.with(get)),
            move |value| {
                ctrl.prefs.edit(|prefs| {
                    set(prefs, value);
                    themes.normalize_source(&mut prefs.appearance.source);
                });
            },
        )
    }

    fn cycle(&self, previous: bool) {
        if keytips::has_active_modal_scope() {
            return;
        }
        self.page.update(|p| *p = p.adjacent(previous));
        self.focus.focus();
    }

    pub fn navigation(&self, presentation: Signal<SidebarPresentation, LocalStorage>) -> AnyView {
        install_stylesheet(SHEET, CSS);
        let page = self.page;
        let items: Vec<_> = SettingsTab::ALL
            .into_iter()
            .map(|dest| {
                view! {
                    SettingsCategory(
                        label = Signal::derive_local(move || i18n::text(dest.label_id())),
                        icon = dest.icon(),
                        selected = Signal::derive_local(move || page.get() == dest),
                        shortcut = Signal::derive_local(move || {
                            settings::category_shortcut(
                                page.get().index(),
                                dest.index(),
                                SettingsTab::ALL.len(),
                            )
                        }),
                        on_click = UnsyncCallback::new(move |()| {
                            if page.get_untracked() != dest {
                                page.set(dest);
                            }
                        }),
                    )
                }
                .into_view()
            })
            .collect();

        let nav = self.clone();
        AnyView::new(view! {
            SettingsNavigation(
                presentation = presentation,
                label = Signal::derive_local(|| i18n::text("cal-settings")),
                on:key_down = move |ev| settings::handle_page_cycle(ev, |prev| nav.cycle(prev)),
            ) {
                {items}
            }
        })
    }

    pub fn content(&self) -> AnyView {
        install_stylesheet(SHEET, CSS);
        self.themes.refresh();
        let page = self.page;
        let focus = self.focus;
        let nav = self.clone();
        let body = self.clone();
        AnyView::new(view! {
            SettingsPage(
                heading = Signal::derive_local(move || i18n::text(page.get().label_id())),
                node_ref = focus,
                on:key_down = move |ev| settings::handle_page_cycle(ev, |prev| nav.cycle(prev)),
            ) {
                {move || body.fields(page.get())}
            }
        })
    }

    fn fields(&self, page: SettingsTab) -> AnyView {
        let focus = self.focus;
        match page {
            SettingsTab::Appearance => AppearanceEditor::new(
                self.binding(|p| p.appearance.clone(), |p, v| p.appearance = v),
                self.binding(|p| p.font.clone(), |p, v| p.font = v),
                self.binding(|p| p.animations_enabled, |p, v| p.animations_enabled = v),
                self.themes.clone(),
                focus,
            )
            .view(),
            SettingsTab::Calendar => calendar_tab::render(self, self.controller, focus),
            SettingsTab::Storage => storage_tab::render(self.controller),
        }
    }
}
