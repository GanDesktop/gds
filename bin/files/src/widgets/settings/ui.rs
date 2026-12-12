//! Reactive settings pages editing the persisted application schema.

use gds::ui::settings::appearance::{self, AppearanceEditor};
mod pages;
mod probe;
mod tags;
mod thumbnailers;

use std::rc::Rc;

use gds::appearance::tokens::{COLLAPSED_SIDEBAR_WIDTH, SIDEBAR_WIDTH};
use gds::i18n;
use gds::ui::keytips;
use gds::ui::settings::{
    self, SettingsCategoryProps, SettingsColumnProps, SettingsFooterProps, SettingsNavigationProps,
    SettingsPageProps,
};
use gds::ui::sidebar::SidebarPresentation;

use gds::ui::{FrameContext, time, window::WidthTier};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, ReadSignal, RwSignal, UnsyncCallback};
use zgui::view::{ShowProps, install_stylesheet};

use zgui::{component, include_css, view};

use zgui_ui_primitives::Binding;

use crate::entities::preferences::Preferences;

pub use pages::Page;

const SETTINGS_SHEET: &str = "gds-files-settings";
const SETTINGS_CSS: &str = include_css!("ui.css");

#[derive(Clone)]
pub struct View {
    preferences: ReadSignal<Preferences, LocalStorage>,
    on_apply: Rc<dyn Fn(Preferences)>,
    page: RwSignal<Page, LocalStorage>,
    themes: appearance::Themes,
    tags: tags::Probe,
    thumbnailers: thumbnailers::Probe,
    nav_refs: [NodeRef; Page::ALL.len()],
    page_focus: NodeRef,
    performance_unlocked: RwSignal<bool, LocalStorage>,
}

impl View {
    pub fn new(
        preferences: ReadSignal<Preferences, LocalStorage>,
        on_apply: impl Fn(Preferences) + 'static,
    ) -> Self {
        Self {
            preferences,
            on_apply: Rc::new(on_apply),
            page: RwSignal::new_local(Page::General),
            themes: appearance::Themes::new(&preferences.get_untracked().appearance.source),
            tags: tags::Probe::new(preferences),
            thumbnailers: thumbnailers::Probe::new(preferences),
            nav_refs: std::array::from_fn(|_| NodeRef::new()),
            page_focus: NodeRef::new(),
            performance_unlocked: RwSignal::new_local(false),
        }
    }

    fn apply(&self, change: impl FnOnce(&mut Preferences)) {
        let previous = self.preferences.get_untracked();
        let mut next = previous.clone();
        change(&mut next);
        self.themes.normalize_source(&mut next.appearance.source);
        if next == previous {
            return;
        }
        let language_changed = next.language != previous.language;
        (self.on_apply)(next);
        if language_changed {
            self.page_focus.focus();
        }
    }

    pub(super) fn reset_button(
        &self,
        modified: Signal<bool, LocalStorage>,
        testid: Option<&'static str>,
        on_reset: impl Fn() + Clone + 'static,
    ) -> AnyView {
        gds::ui::settings::reset_button(modified, self.page_focus, testid, on_reset)
    }

    pub(super) fn reset<T: PartialEq + 'static>(
        &self,
        get: fn(&Preferences) -> T,
        set: fn(&mut Preferences, T),
    ) -> AnyView {
        let preferences = self.preferences;
        let view = self.clone();
        let modified =
            Signal::derive_local(move || preferences.with(get) != get(&Preferences::default()));
        self.reset_button(modified, None, move || {
            view.apply(|preferences| set(preferences, get(&Preferences::default())));
        })
    }

    pub(super) fn toggle_with_reset(
        &self,
        label: &'static str,
        help: Option<&'static str>,
        get: fn(&Preferences) -> bool,
        set: fn(&mut Preferences, bool),
        reset_fn: fn(&mut Preferences),
    ) -> AnyView {
        let view = self.clone();
        gds::ui::settings::toggle_with_reset(
            label,
            help,
            self.binding(get, set),
            get(&Preferences::default()),
            self.page_focus,
            move || view.apply(reset_fn),
        )
    }

    pub(super) fn toggle(
        &self,
        label: &'static str,
        help: Option<&'static str>,
        get: fn(&Preferences) -> bool,
        set: fn(&mut Preferences, bool),
    ) -> AnyView {
        gds::ui::settings::toggle_setting(
            label,
            help,
            self.binding(get, set),
            get(&Preferences::default()),
            self.page_focus,
        )
    }

    pub(super) fn binding<T: Clone + PartialEq + 'static>(
        &self,
        get: fn(&Preferences) -> T,
        set: fn(&mut Preferences, T),
    ) -> Binding<T> {
        let preferences = self.preferences;
        let view = self.clone();
        Binding::controlled(
            Signal::derive_local(move || preferences.with(get)),
            move |value| {
                view.apply(|p| set(p, value));
            },
        )
    }

    fn appearance(&self) -> AnyView {
        AppearanceEditor::new(
            self.binding(|p| p.appearance.clone(), |p, v| p.appearance = v),
            self.binding(|p| p.font.clone(), |p, v| p.font = v),
            self.binding(|p| p.animations_enabled, |p, v| p.animations_enabled = v),
            self.themes.clone(),
            self.page_focus,
        )
        .with_icon_theme(self.binding(|p| p.icon_theme.clone(), |p, v| p.icon_theme = v))
        .view()
    }

    fn contents(&self) -> AnyView {
        let fields = self.clone();
        match self.page.get() {
            Page::General => {
                let language = self.binding(|p| p.language, |p, v| p.language = v);
                let time_format_raw = self.binding(|p| p.time_format, |p, v| p.time_format = v);
                let time_format = Binding::controlled(
                    Signal::derive_local(move || match time_format_raw.get().unwrap_or_default() {
                        time::Format::Absolute => "absolute".to_owned(),
                        time::Format::Relative => "relative".to_owned(),
                    }),
                    move |value: String| match value.as_str() {
                        "absolute" => time_format_raw.write(time::Format::Absolute),
                        "relative" => time_format_raw.write(time::Format::Relative),
                        _ => {}
                    },
                );
                let focus = self.page_focus;
                AnyView::new(view! {
                    SettingsColumn {
                        column(class = "gds-setting-form") {
                            {settings::language_setting("form-language", language, focus)}
                            {settings::select_setting(
                                "form-time-format",
                                None,
                                time_format,
                                "relative",
                                &[
                                    ("absolute", "form-time-absolute"),
                                    ("relative", "form-time-relative"),
                                ],
                                focus,
                            )}
                        }
                    }
                })
            }
            Page::Appearance => self.appearance(),
            Page::Files => AnyView::new(view! {
                SettingsColumn {
                    {fields.toggle(
                        "sidebar-show-quick-access",
                        None,
                        |p| p.files.sidebar.show_quick_access,
                        |p, v| p.files.sidebar.show_quick_access = v,
                    )}
                    {fields.toggle(
                        "sidebar-show-volumes",
                        None,
                        |p| p.files.sidebar.show_volumes,
                        |p, v| p.files.sidebar.show_volumes = v,
                    )}
                    {fields.toggle(
                        "auto-focus-search",
                        Some("auto-focus-search-help"),
                        |p| p.files.auto_focus_search,
                        |p, v| p.files.auto_focus_search = v,
                    )}
                }
            }),
            Page::Terminal => {
                let preferences = self.preferences;
                let view = self.clone();
                AnyView::new(view! {
                    SettingsColumn {
                        {fields.toggle_with_reset(
                            "files-terminal-enabled",
                            None,
                            Preferences::terminal_enabled,
                            |p, v| p.terminal_enabled = Some(v),
                            |p| p.terminal_enabled = Preferences::default().terminal_enabled,
                        )}
                        Show(when = move || preferences.with(Preferences::terminal_enabled)) {
                            {{
                                let terminal = gds::ui::terminal::settings_editor(
                                    view.binding(|p| p.terminal.clone(), |p, v| p.terminal = v),
                                    view.page_focus,
                                );
                                view! {
                                    box { {terminal} }
                                }
                            }}
                        }
                    }
                })
            }
            Page::Extensions => AnyView::new(view! {
                SettingsColumn {
                    {fields.tags_section()}
                    box(class = "gds-settings-extensions__divider") {}
                    {fields.thumbnailers_section()}
                }
            }),
            Page::Performance => self.performance(),
        }
    }

    pub(super) fn adjacent(page: Page, backwards: bool) -> Page {
        Page::ALL[gds::ui::settings::adjacent_page(page.index(), Page::ALL.len(), backwards)]
    }

    pub fn cycle_page(&self, backwards: bool) {
        if keytips::has_active_modal_scope() {
            return;
        }
        self.page
            .set(Self::adjacent(self.page.get_untracked(), backwards));
        self.page_focus.focus();
    }

    fn handle_cycle_shortcut(
        &self,
        event: &mut zgui::view::EventCx<'_, zgui::view::events::KeyDown>,
    ) {
        gds::ui::settings::handle_page_cycle(event, |previous| self.cycle_page(previous));
    }

    fn navigation_item(&self, destination: Page) -> AnyView {
        let page = self.page;
        AnyView::new(view! {
            SettingsCategory(
                label=Signal::derive_local(move||i18n::text(destination.label_id())),
                icon=destination.icon(),
                selected=Signal::derive_local(move||page.get()==destination),
                shortcut=Signal::derive_local(move||gds::ui::settings::category_shortcut(page.get().index(), destination.index(), Page::ALL.len())),
                node_ref=self.nav_refs[destination.index()],
                attr:data-testid=format!("settings-page-{}",destination.index()),
                on_click=UnsyncCallback::new(move|()| {if page.get_untracked()!=destination {page.set(destination)}}),
            )
        })
    }

    /// Uses the host frame's synchronized sidebar width without painting an extra surface.
    pub fn sidebar(&self, presentation: SidebarPresentation) -> AnyView {
        let view = self.clone();
        AnyView::new(view! {
            SettingsSidebar(view = view, presentation = presentation)
        })
    }

    pub fn content(&self) -> AnyView {
        install_stylesheet(SETTINGS_SHEET, SETTINGS_CSS);
        self.themes.refresh();
        let page = self.page;
        let focus = self.page_focus;
        let contents = self.clone();
        let navigation = self.clone();
        AnyView::new(view! {
            SettingsPage(
                heading = Signal::derive_local(move || i18n::text(page.get().label_id())),
                node_ref = focus,
                on:key_down = move |event| navigation.handle_cycle_shortcut(event),
            ) {
                {move || contents.contents()}
            }
        })
    }

    pub fn footer_text(&self) -> AnyView {
        install_stylesheet(SETTINGS_SHEET, SETTINGS_CSS);
        AnyView::new(view! {
            SettingsFooter(label = Signal::derive_local(|| i18n::text("settings-auto-apply")))
        })
    }
}

#[component]
fn SettingsSidebar(view: View, presentation: SidebarPresentation) -> impl IntoView {
    install_stylesheet(SETTINGS_SHEET, SETTINGS_CSS);
    let frame_sidebar_width = FrameContext::current().and_then(|ctx| ctx.sidebar_width);
    let initial_frame_width = frame_sidebar_width.map(|sig| sig.get_untracked());
    let window = zgui::prelude::try_use_window();
    let pres_sig = Signal::derive_local(move || {
        if window.as_ref().is_some_and(|w| {
            let width = w.size().get().width.0;
            width > 0.0 && WidthTier::from_width(width) == WidthTier::Micro
        }) {
            return SidebarPresentation::from_width(
                COLLAPSED_SIDEBAR_WIDTH,
                SIDEBAR_WIDTH,
                COLLAPSED_SIDEBAR_WIDTH,
            );
        }
        if let (Some(width_sig), Some(initial_w)) = (frame_sidebar_width, initial_frame_width) {
            let live_w = width_sig.get();
            if (initial_w - presentation.width()).abs() < 0.5 || (live_w - initial_w).abs() >= 0.5 {
                return SidebarPresentation::from_width(
                    live_w,
                    SIDEBAR_WIDTH,
                    COLLAPSED_SIDEBAR_WIDTH,
                );
            }
        }
        presentation
    });

    let navigation = view.clone();
    let items = Page::ALL
        .into_iter()
        .map(|destination| view.navigation_item(destination))
        .collect::<Vec<_>>();

    view! {
        SettingsNavigation(
            presentation = pres_sig,
            label = Signal::derive_local(|| i18n::text("settings")),
            on:key_down = move |event| navigation.handle_cycle_shortcut(event),
        ) { {items} }
    }
}

impl IntoView for View {
    type Output = AnyView;

    fn into_view(self) -> Self::Output {
        self.content()
    }
}

#[cfg(test)]
mod tests;
