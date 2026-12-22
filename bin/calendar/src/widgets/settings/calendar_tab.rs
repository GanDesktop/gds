//! Calendar & Time settings tab including timezone rails, timeline snap, and secondary calendar overlay.

use gds::{
    app::Gds,
    i18n,
    ui::{
        ToggleSwitchProps,
        field::{FieldLabelProps, SearchChoiceFieldProps, SearchOption},
        notifications,
        settings::{
            self, SettingActionsProps, SettingControlProps, SettingDescriptionProps,
            SettingLabelProps, SettingRowProps, SettingSectionProps, SettingsColumnProps,
        },
    },
};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

use super::SettingsView;
use crate::{
    entities::SecondaryCalendar,
    features::workspace_state::{CalendarController, CalendarPreferences, WeekStartPref},
    shared::time::COMMON_TIMEZONES,
};

static WEEK_OPTIONS: &[(&str, &str)] = &[
    ("monday", "cal-pref-week-monday"),
    ("sunday", "cal-pref-week-sunday"),
];
static SECONDARY_CAL_OPTIONS: &[(&str, &str)] = &[
    ("none", "cal-alt-none"),
    ("chinese", "cal-alt-chinese"),
    ("islamic", "cal-alt-islamic"),
    ("hebrew", "cal-alt-hebrew"),
    ("japanese", "cal-alt-japanese"),
    ("persian", "cal-alt-persian"),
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
static SNAP_OPTIONS: &[(&str, &str)] = &[
    ("1", "cal-snap-1"),
    ("5", "cal-snap-5"),
    ("10", "cal-snap-10"),
    ("15", "cal-snap-15"),
    ("30", "cal-snap-30"),
];
static DURATION_OPTIONS: &[(&str, &str)] = &[
    ("15", "cal-dur-15"),
    ("30", "cal-dur-30"),
    ("45", "cal-dur-45"),
    ("60", "cal-dur-60"),
];

pub(super) fn render(
    settings_view: &SettingsView,
    ctrl: CalendarController,
    focus: NodeRef,
) -> AnyView {
    let defaults = CalendarPreferences::default();
    let lang_bind = settings_view.binding(|p| p.language, |p, v| p.language = v);
    let week_start = Binding::controlled(
        Signal::derive_local({
            let sig = ctrl.prefs.signal();
            move || match sig.with(|p| p.week_start) {
                WeekStartPref::Monday => "monday".to_owned(),
                WeekStartPref::Sunday => "sunday".to_owned(),
            }
        }),
        move |value: String| {
            ctrl.prefs.edit(|p| {
                p.week_start = if value == "sunday" {
                    WeekStartPref::Sunday
                } else {
                    WeekStartPref::Monday
                };
            });
        },
    );
    let secondary_cal = Binding::controlled(
        Signal::derive_local({
            let sig = ctrl.prefs.signal();
            move || sig.with(|p| p.secondary_calendar.as_str().to_owned())
        }),
        move |value: String| {
            let parsed = SecondaryCalendar::from_str_opt(&value).unwrap_or(SecondaryCalendar::None);
            ctrl.prefs.edit(|p| p.secondary_calendar = parsed);
        },
    );
    let use_24h = settings_view.binding(|p| p.use_24h, |p, v| p.use_24h = v);
    let show_iso = settings_view.binding(|p| p.show_iso_weeks, |p, v| p.show_iso_weeks = v);
    let show_sec_gutter = settings_view.binding(
        |p| p.show_secondary_tz_gutter,
        |p, v| p.show_secondary_tz_gutter = v,
    );
    let show_declined = settings_view.binding(|p| p.show_declined, |p, v| p.show_declined = v);
    let low_noise = settings_view.binding(|p| p.low_noise_mode, |p, v| p.low_noise_mode = v);
    let close_to_bg =
        settings_view.binding(|p| p.close_to_background, |p, v| p.close_to_background = v);
    let autostart =
        Binding::controlled(
            Signal::derive_local({
                let sig = ctrl.prefs.signal();
                move || sig.with(|p| p.background_autostart)
            }),
            move |next: bool| {
                ctrl.prefs.edit(|p| p.background_autostart = next);
                if !ctrl.is_headless()
                    && let Some(gds) = Gds::try_current()
                {
                    drop(gds.tasks().spawn_ui(
                        "Configure Calendar Daemon Autostart",
                        async move {
                            crate::features::daemon::autostart::set_autostart_enabled(next).await
                        },
                        move |result| match result {
                            Ok(Ok(_)) => {
                                let msg = if next {
                                    "Calendar reminder daemon autostart enabled"
                                } else {
                                    "Calendar reminder daemon autostart disabled"
                                };
                                notifications::success(msg);
                            }
                            Ok(Err(err)) => {
                                notifications::error(format!("Autostart update failed: {err}"));
                            }
                            Err(err) => {
                                notifications::error(format!("Autostart task failed: {err}"));
                            }
                        },
                    ));
                }
            },
        );
    let primary_tz = settings_view.binding(|p| p.display_tz.clone(), |p, v| p.display_tz = v);
    let secondary_tz = Binding::controlled(
        Signal::derive_local({
            let sig = ctrl.prefs.signal();
            move || sig.with(|p| p.secondary_tz.clone().unwrap_or_else(|| "none".to_owned()))
        }),
        move |value: String| {
            ctrl.prefs.edit(|p| {
                p.secondary_tz = (value != "none").then_some(value);
            });
        },
    );
    let default_rem = Binding::controlled(
        Signal::derive_local({
            let sig = ctrl.prefs.signal();
            move || {
                sig.with(|p| {
                    p.default_reminder_min
                        .map(|m| m.to_string())
                        .unwrap_or_else(|| "none".to_owned())
                })
            }
        }),
        move |value: String| {
            ctrl.prefs.edit(|p| {
                p.default_reminder_min = value.parse::<i64>().ok();
            });
        },
    );
    let snap_minutes = Binding::controlled(
        Signal::derive_local({
            let sig = ctrl.prefs.signal();
            move || sig.with(|p| p.timeline_snap_minutes.to_string())
        }),
        move |value: String| {
            if let Ok(mins) = value.parse::<u16>() {
                ctrl.set_timeline_snap_minutes(mins);
            }
        },
    );
    let default_duration = Binding::controlled(
        Signal::derive_local({
            let sig = ctrl.prefs.signal();
            move || sig.with(|p| p.default_event_duration_min.to_string())
        }),
        move |value: String| {
            if let Ok(mins) = value.parse::<u16>() {
                ctrl.prefs
                    .edit(|p| p.default_event_duration_min = mins.max(1));
            }
        },
    );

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
            {settings::select_setting(
                "cal-pref-secondary-calendar",
                Some("cal-pref-secondary-calendar-desc"),
                secondary_cal,
                "none",
                SECONDARY_CAL_OPTIONS,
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
            {settings::select_setting(
                "cal-pref-timeline-snap",
                Some("cal-pref-timeline-snap-desc"),
                snap_minutes,
                "5",
                SNAP_OPTIONS,
                focus,
            )}
            {settings::select_setting(
                "cal-pref-default-duration",
                Some("cal-pref-default-duration-desc"),
                default_duration,
                "30",
                DURATION_OPTIONS,
                focus,
            )}
            {settings::toggle_setting(
                "cal-pref-show-declined",
                Some("cal-pref-show-declined-desc"),
                show_declined,
                defaults.show_declined,
                focus,
            )}
            {settings::toggle_setting(
                "cal-pref-low-noise",
                Some("cal-pref-low-noise-desc"),
                low_noise,
                defaults.low_noise_mode,
                focus,
            )}
            SettingSection(title = Signal::derive_local(|| i18n::text("cal-pref-background-section"))) {
                {toggle_switch_row(
                    "cal-pref-background-autostart",
                    "cal-pref-background-autostart-desc",
                    autostart,
                )}
                {toggle_switch_row(
                    "cal-pref-close-to-background",
                    "cal-pref-close-to-background-desc",
                    close_to_bg,
                )}
            }
        }
    })
}

fn toggle_switch_row(
    label_id: &'static str,
    desc_id: &'static str,
    checked: Binding<bool>,
) -> AnyView {
    let title_ref = NodeRef::new();
    AnyView::new(view! {
        SettingRow {
            SettingLabel {
                FieldLabel(node_ref = title_ref) { {move || i18n::text(label_id)} }
                SettingDescription { {move || i18n::text(desc_id)} }
            }
            SettingActions {
                SettingControl {
                    ToggleSwitch(checked = checked, labelled_by = Some(title_ref))
                }
            }
        }
    })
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
