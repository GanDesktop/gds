//! Calendar Preferences subpage built on GDS SettingsNavigation, SettingsPage, and AppearanceEditor,
//! including interactive Loopback CalDAV sync and side-by-side ETag Conflict Resolution.

use gds::{
    i18n,
    ui::{
        IconName, IconProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::{FieldLabelProps, SearchChoiceFieldProps, SearchOption},
        keytips,
        settings::{
            self, SettingActionsProps, SettingControlProps, SettingDescriptionProps,
            SettingLabelProps, SettingRowProps, SettingSectionProps, SettingsCategoryProps,
            SettingsColumnProps, SettingsNavigationProps, SettingsPageProps,
            appearance::{AppearanceEditor, Themes},
        },
        sidebar::SidebarPresentation,
    },
};
use zgui::{include_css, prelude::*, reactive::UnsyncCallback, view::install_stylesheet};
use zgui_ui_primitives::Binding;

use crate::{
    entities::ConflictResolution,
    features::workspace_state::{
        CalendarController, CalendarPreferences, SettingsCategory as SettingsTab, WeekStartPref,
    },
    shared::time::{COMMON_TIMEZONES, format_event_count},
};

const SHEET: &str = "gds-calendar-settings";
const CSS: &str = include_css!("settings.css");

trait SettingsTabExt {
    const ALL: [SettingsTab; 3];
    fn index(self) -> usize;
    fn label_id(self) -> &'static str;
    fn icon(self) -> IconName;
    fn adjacent(self, previous: bool) -> SettingsTab;
}

impl SettingsTabExt for SettingsTab {
    const ALL: [Self; 3] = [Self::Appearance, Self::Calendar, Self::Storage];

    fn index(self) -> usize {
        match self {
            Self::Appearance => 0,
            Self::Calendar => 1,
            Self::Storage => 2,
        }
    }

    fn label_id(self) -> &'static str {
        match self {
            Self::Appearance => "cal-settings-appearance",
            Self::Calendar => "cal-settings-calendar",
            Self::Storage => "cal-settings-storage",
        }
    }

    fn icon(self) -> IconName {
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

    fn binding<T: Clone + PartialEq + 'static>(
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

    #[allow(clippy::too_many_lines)]
    fn fields(&self, page: SettingsTab) -> AnyView {
        let defaults = CalendarPreferences::default();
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
            SettingsTab::Calendar => {
                let lang_bind = self.binding(|p| p.language, |p, v| p.language = v);
                let week_start = Binding::controlled(
                    Signal::derive_local({
                        let sig = self.controller.prefs.signal();
                        move || match sig.with(|p| p.week_start) {
                            WeekStartPref::Monday => "monday".to_owned(),
                            WeekStartPref::Sunday => "sunday".to_owned(),
                        }
                    }),
                    {
                        let ctrl = self.controller;
                        move |value: String| {
                            ctrl.prefs.edit(|p| {
                                p.week_start = if value == "sunday" {
                                    WeekStartPref::Sunday
                                } else {
                                    WeekStartPref::Monday
                                };
                            });
                        }
                    },
                );
                let use_24h = self.binding(|p| p.use_24h, |p, v| p.use_24h = v);
                let show_iso = self.binding(|p| p.show_iso_weeks, |p, v| p.show_iso_weeks = v);
                let show_sec_gutter = self.binding(
                    |p| p.show_secondary_tz_gutter,
                    |p, v| p.show_secondary_tz_gutter = v,
                );
                let show_declined = self.binding(|p| p.show_declined, |p, v| p.show_declined = v);
                let primary_tz = self.binding(|p| p.display_tz.clone(), |p, v| p.display_tz = v);
                let secondary_tz = Binding::controlled(
                    Signal::derive_local({
                        let sig = self.controller.prefs.signal();
                        move || {
                            sig.with(|p| {
                                p.secondary_tz.clone().unwrap_or_else(|| "none".to_owned())
                            })
                        }
                    }),
                    {
                        let ctrl = self.controller;
                        move |value: String| {
                            ctrl.prefs.edit(|p| {
                                p.secondary_tz = (value != "none").then_some(value);
                            });
                        }
                    },
                );
                let default_rem = Binding::controlled(
                    Signal::derive_local({
                        let sig = self.controller.prefs.signal();
                        move || {
                            sig.with(|p| {
                                p.default_reminder_min
                                    .map(|m| m.to_string())
                                    .unwrap_or_else(|| "none".to_owned())
                            })
                        }
                    }),
                    {
                        let ctrl = self.controller;
                        move |value: String| {
                            ctrl.prefs.edit(|p| {
                                p.default_reminder_min = value.parse::<i64>().ok();
                            });
                        }
                    },
                );

                static WEEK_OPTIONS: &[(&str, &str)] = &[
                    ("monday", "cal-pref-week-monday"),
                    ("sunday", "cal-pref-week-sunday"),
                ];
                static REM_OPTIONS: &[(&str, &str)] = &[
                    ("none", "cal-rem-none"),
                    ("5", "cal-rem-5"),
                    ("10", "cal-rem-10"),
                    ("15", "cal-rem-15"),
                    ("30", "cal-rem-30"),
                    ("60", "cal-rem-60"),
                    ("1440", "cal-rem-1440"),
                ];

                AnyView::new(view! {
                    SettingsColumn {
                        {settings::language_setting("cal-pref-language", lang_bind, focus)}
                        {settings::select_setting(
                            "cal-pref-week-start",
                            Some("cal-pref-week-start-desc"),
                            week_start,
                            "monday",
                            WEEK_OPTIONS,
                            focus,
                        )}
                        {settings::toggle_setting(
                            "cal-pref-24h",
                            Some("cal-pref-24h-desc"),
                            use_24h,
                            defaults.use_24h,
                            focus,
                        )}
                        {settings::toggle_setting(
                            "cal-pref-iso-weeks",
                            Some("cal-pref-iso-weeks-desc"),
                            show_iso,
                            defaults.show_iso_weeks,
                            focus,
                        )}
                        {tz_search_setting(
                            "cal-pref-display-tz",
                            "cal-pref-display-tz-desc",
                            primary_tz,
                            &defaults.display_tz,
                            false,
                            focus,
                        )}
                        {tz_search_setting(
                            "cal-pref-secondary-tz",
                            "cal-pref-secondary-tz-desc",
                            secondary_tz,
                            defaults.secondary_tz.as_deref().unwrap_or("none"),
                            true,
                            focus,
                        )}
                        {settings::toggle_setting(
                            "cal-pref-secondary-gutter",
                            Some("cal-pref-secondary-gutter-desc"),
                            show_sec_gutter,
                            defaults.show_secondary_tz_gutter,
                            focus,
                        )}
                        {settings::select_setting(
                            "cal-pref-default-reminder",
                            Some("cal-pref-default-reminder-desc"),
                            default_rem,
                            "15",
                            REM_OPTIONS,
                            focus,
                        )}
                        {settings::toggle_setting(
                            "cal-pref-show-declined",
                            Some("cal-pref-show-declined-desc"),
                            show_declined,
                            defaults.show_declined,
                            focus,
                        )}
                    }
                })
            }
            SettingsTab::Storage => {
                let ctrl = self.controller;
                let caldav = ctrl.caldav;
                let vdir_path = ctrl.vdir_root_display();
                AnyView::new(view! {
                    SettingsColumn {
                        SettingSection(title = Signal::derive_local(|| i18n::text("cal-sync-section-title"))) {
                            SettingRow {
                                SettingLabel {
                                    {move || {
                                        if caldav.running.get() {
                                            i18n::text("cal-sync-status-live")
                                        } else {
                                            i18n::text("cal-sync-status-idle")
                                        }
                                    }}
                                    SettingDescription {
                                        {move || {
                                            let url = caldav.server_url.get();
                                            let summary = caldav.last_summary.get();
                                            if !url.is_empty() && !summary.is_empty() {
                                                format!("{url} · {summary}")
                                            } else if !url.is_empty() {
                                                url
                                            } else {
                                                i18n::text("cal-sync-idle-desc")
                                            }
                                        }}
                                    }
                                }
                                SettingControl {
                                    Button(
                                        variant = ButtonVariant::Default,
                                        size = ButtonSize::Sm,
                                        icon = IconName::RefreshCw,
                                        loading = Signal::derive_local(move || caldav.busy.get()),
                                        on:click = move |_| ctrl.start_caldav_sync(),
                                    ) {
                                        {move || {
                                            if caldav.running.get() {
                                                i18n::text("cal-sync-now")
                                            } else {
                                                i18n::text("cal-sync-start")
                                            }
                                        }}
                                    }
                                }
                            }
                            SettingRow {
                                SettingLabel {
                                    {move || i18n::text("cal-sync-token-title")}
                                    SettingDescription {
                                        {move || {
                                            let tok = caldav.sync_token.get();
                                            let etags = caldav.synced_etags.get();
                                            let webcal = caldav.webcal_imported.get();
                                            let webcal_u = caldav.webcal_url.get();
                                            if tok.is_empty() {
                                                i18n::text("cal-sync-token-empty")
                                            } else {
                                                format!(
                                                    "sync-token: {tok} · {etags} tracked ETags · {webcal} webcal ({webcal_u})"
                                                )
                                            }
                                        }}
                                    }
                                }
                                SettingControl {
                                    row(class = "cal-sync-btn-group") {
                                        Button(
                                            variant = ButtonVariant::Outline,
                                            size = ButtonSize::Sm,
                                            icon = IconName::Zap,
                                            loading = Signal::derive_local(move || caldav.busy.get()),
                                            on:click = move |_| ctrl.simulate_caldav_push(),
                                        ) { {i18n::text_untracked("cal-sync-push-sim")} }
                                        Button(
                                            variant = ButtonVariant::Outline,
                                            size = ButtonSize::Sm,
                                            icon = IconName::TriangleAlert,
                                            loading = Signal::derive_local(move || caldav.busy.get()),
                                            on:click = move |_| ctrl.simulate_caldav_conflict(),
                                        ) { {i18n::text_untracked("cal-sync-conflict-sim")} }
                                    }
                                }
                            }

                            // Interactive Side-by-Side ETag Conflict Resolution Card(s)
                            {move || {
                                let conflicts = caldav.conflicts.get();
                                if conflicts.is_empty() {
                                    return AnyView::new(());
                                }
                                let cards: Vec<AnyView> = conflicts
                                    .into_iter()
                                    .map(|entry| {
                                        let keep_conflict = entry.conflict.clone();
                                        let accept_conflict = entry.conflict.clone();
                                        let local_etag = entry.conflict.local_etag.clone();
                                        let remote_etag = entry
                                            .conflict
                                            .remote_etag
                                            .clone()
                                            .unwrap_or_else(|| "deleted".to_owned());
                                        let scope_badge = format!(
                                            "{} / {}",
                                            entry.conflict.calendar_id,
                                            entry.conflict.uid
                                        );
                                        AnyView::new(view! {
                                            column(class = "cal-sync-conflict-card") {
                                                row(class = "cal-sync-conflict-head") {
                                                    Icon(name = IconName::TriangleAlert, size = 15.0, class = "cal-sync-conflict-icon")
                                                    text(class = "cal-sync-conflict-title") {
                                                        {i18n::text_untracked("cal-sync-conflict-title")}
                                                    }
                                                    text(class = "cal-badge cal-badge--warning cal-tabular cal-ellipsis") {
                                                        {scope_badge}
                                                    }
                                                }
                                                row(class = "cal-sync-conflict-grid") {
                                                    column(class = "cal-sync-conflict-col") {
                                                        text(class = "cal-sync-conflict-label") {
                                                            {i18n::text_untracked("cal-sync-conflict-local")}
                                                        }
                                                        text(class = "cal-sync-conflict-summary") {
                                                            {entry.local_summary}
                                                        }
                                                        text(class = "cal-sync-conflict-etag cal-tabular") {
                                                            {format!("ETag: {local_etag}")}
                                                        }
                                                    }
                                                    column(class = "cal-sync-conflict-col") {
                                                        text(class = "cal-sync-conflict-label") {
                                                            {i18n::text_untracked("cal-sync-conflict-remote")}
                                                        }
                                                        text(class = "cal-sync-conflict-summary") {
                                                            {entry.remote_summary}
                                                        }
                                                        text(class = "cal-sync-conflict-etag cal-tabular") {
                                                            {format!("ETag: {remote_etag}")}
                                                        }
                                                    }
                                                }
                                                row(class = "cal-sync-conflict-actions") {
                                                    Button(
                                                        variant = ButtonVariant::Default,
                                                        size = ButtonSize::Sm,
                                                        icon = IconName::Upload,
                                                        loading = Signal::derive_local(move || caldav.busy.get()),
                                                        on:click = move |_| {
                                                            ctrl.resolve_caldav_conflict(
                                                                keep_conflict.clone(),
                                                                ConflictResolution::KeepLocalForcePush,
                                                            );
                                                        },
                                                    ) { {i18n::text_untracked("cal-sync-keep-local")} }
                                                    Button(
                                                        variant = ButtonVariant::Outline,
                                                        size = ButtonSize::Sm,
                                                        icon = IconName::Download,
                                                        loading = Signal::derive_local(move || caldav.busy.get()),
                                                        on:click = move |_| {
                                                            ctrl.resolve_caldav_conflict(
                                                                accept_conflict.clone(),
                                                                ConflictResolution::AcceptRemote,
                                                            );
                                                        },
                                                    ) { {i18n::text_untracked("cal-sync-accept-remote")} }
                                                }
                                            }
                                        })
                                    })
                                    .collect();
                                AnyView::new(view! {
                                    column(class = "cal-sync-conflicts") { {cards} }
                                })
                            }}
                        }

                        SettingSection(title = Signal::derive_local(|| i18n::text("cal-vdir-section-title"))) {
                            SettingRow {
                                SettingLabel {
                                    {move || i18n::text("cal-vdir-root-label")}
                                    SettingDescription { {vdir_path} }
                                }
                                SettingControl {
                                    Button(
                                        variant = ButtonVariant::Outline,
                                        size = ButtonSize::Sm,
                                        icon = IconName::Upload,
                                        on:click = move |_| ctrl.open_sample_invitation_import(),
                                    ) { {i18n::text_untracked("cal-import-ics")} }
                                }
                            }
                            {move || {
                                ctrl.collections()
                                    .into_iter()
                                    .map(|col| {
                                        let id = col.id.clone();
                                        let count = ctrl.collection_event_count(&col.id);
                                        AnyView::new(view! {
                                            SettingRow {
                                                SettingLabel {
                                                    {col.display_name}
                                                    SettingDescription {
                                                        {format!("{} · {}", col.id, format_event_count(count))}
                                                    }
                                                }
                                                SettingControl {
                                                    Button(
                                                        variant = ButtonVariant::Outline,
                                                        size = ButtonSize::Sm,
                                                        icon = IconName::Download,
                                                        on:click = move |_| ctrl.export_collection_ics(&id),
                                                    ) { {i18n::text_untracked("cal-export-ics")} }
                                                }
                                            }
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            }}
                        }
                    }
                })
            }
        }
    }
}

fn tz_search_setting(
    label_id: &'static str,
    desc_id: &'static str,
    value: Binding<String>,
    default_tz: &str,
    allow_none: bool,
    focus: NodeRef,
) -> AnyView {
    let title_ref = NodeRef::new();
    let default_owned = default_tz.to_owned();
    let default_for_mod = default_owned.clone();
    let modified = Signal::derive_local(move || value.get().is_some_and(|v| v != default_for_mod));
    let reset = settings::reset_button(modified, focus, None, move || {
        value.write(default_owned.clone());
    });
    let options = Signal::derive_local(move || {
        let mut items = Vec::with_capacity(chrono_tz::TZ_VARIANTS.len() + 2);
        if allow_none {
            items.push(SearchOption::new("none", i18n::text("cal-tz-none")));
        }
        for &(id, label) in COMMON_TIMEZONES {
            items.push(SearchOption::new(id, label).with_keywords([id]));
        }
        for tz in chrono_tz::TZ_VARIANTS {
            let name = tz.name();
            if COMMON_TIMEZONES.iter().any(|&(id, _)| id == name) {
                continue;
            }
            items.push(
                SearchOption::new(name, name.replace('_', " ")).with_keywords([name.to_owned()]),
            );
        }
        items
    });
    AnyView::new(view! {
        SettingRow {
            SettingLabel {
                FieldLabel(node_ref = title_ref) { {move || i18n::text(label_id)} }
                SettingDescription { {move || i18n::text(desc_id)} }
            }
            SettingActions {
                {reset}
                SettingControl {
                    SearchChoiceField(
                        value = value,
                        options = options,
                        labelled_by = Some(title_ref),
                        label = Signal::derive_local(move || i18n::text(label_id)),
                    )
                }
            }
        }
    })
}
