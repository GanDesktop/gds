//! Persisted calendar preferences (`$XDG_CONFIG_HOME/gds/app/calendar/settings.toml`).

use std::{fs, path::PathBuf};

use chrono::{Datelike as _, NaiveDate};
use chrono_tz::Tz;
use gds::{
    app::Gds,
    appearance::{theme, typography},
    i18n::Language,
    ui::notifications,
};
use serde::{Deserialize, Serialize};
use zgui::prelude::*;

use super::CalendarView;
use crate::{
    entities::{SecondaryCalendar, WeekStart, WeekTimeline},
    shared::time::parse_tz,
};

#[allow(dead_code)]
#[must_use]
pub const fn recommended_secondary_calendar(lang: Language) -> SecondaryCalendar {
    match lang {
        Language::Chinese => SecondaryCalendar::Chinese,
        Language::English => SecondaryCalendar::None,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WeekStartPref {
    #[default]
    Monday,
    Sunday,
}

impl From<WeekStartPref> for WeekStart {
    fn from(value: WeekStartPref) -> Self {
        match value {
            WeekStartPref::Monday => Self::Monday,
            WeekStartPref::Sunday => Self::Sunday,
        }
    }
}

impl From<WeekStart> for WeekStartPref {
    fn from(value: WeekStart) -> Self {
        match value {
            WeekStart::Monday => Self::Monday,
            WeekStart::Sunday => Self::Sunday,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RightPaneTab {
    #[default]
    Details,
    Tasks,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarPreferences {
    pub language: Option<Language>,
    pub appearance: theme::Appearance,
    pub font: typography::Preferences,
    pub animations_enabled: Option<bool>,
    pub week_start: WeekStartPref,
    pub use_24h: bool,
    pub show_iso_weeks: bool,
    pub secondary_calendar: SecondaryCalendar,
    pub display_tz: String,
    pub secondary_tz: Option<String>,
    pub show_secondary_tz_gutter: bool,
    pub default_reminder_min: Option<i64>,
    pub show_declined: bool,
    pub low_noise_mode: bool,
    pub user_email: String,
    pub inspector_open: bool,
    pub tasks_dock_open: bool,
    pub right_pane_tab: RightPaneTab,
    pub sidebar_collapsed: Option<bool>,
    pub timeline_px_per_hour: f32,
    pub timeline_snap_minutes: u16,
    pub default_event_duration_min: u16,
    pub background_autostart: bool,
    pub close_to_background: bool,
}

impl Default for CalendarPreferences {
    fn default() -> Self {
        Self {
            language: None,
            appearance: theme::Appearance::default(),
            font: typography::Preferences::default(),
            animations_enabled: Some(true),
            week_start: WeekStartPref::Monday,
            use_24h: true,
            show_iso_weeks: true,
            secondary_calendar: SecondaryCalendar::None,
            display_tz: "Asia/Shanghai".to_owned(),
            secondary_tz: Some("UTC".to_owned()),
            show_secondary_tz_gutter: false,
            default_reminder_min: Some(15),
            show_declined: false,
            low_noise_mode: false,
            user_email: String::new(),
            inspector_open: false,
            tasks_dock_open: false,
            right_pane_tab: RightPaneTab::Details,
            sidebar_collapsed: None,
            timeline_px_per_hour: crate::entities::TimelineScale::DEFAULT_PX_PER_HOUR,
            timeline_snap_minutes: crate::entities::DEFAULT_SNAP_MINUTES,
            default_event_duration_min: 30,
            background_autostart: false,
            close_to_background: false,
        }
    }
}

impl CalendarPreferences {
    pub fn display_zone(&self) -> Tz {
        parse_tz(&self.display_tz)
    }

    pub fn secondary_zone(&self) -> Option<Tz> {
        self.secondary_tz
            .as_deref()
            .filter(|tz| !tz.is_empty() && *tz != self.display_tz)
            .and_then(|tz| tz.parse::<Tz>().ok())
    }
}

pub fn default_config_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("io.github", "GanDesktop", "gds")
        .map(|dirs| dirs.config_dir().join("app/calendar/settings.toml"))
}

#[must_use]
pub fn date_in_same_period(
    anchor: NaiveDate,
    today: NaiveDate,
    view: CalendarView,
    week_start: WeekStart,
) -> bool {
    match view {
        CalendarView::Year => anchor.year() == today.year(),
        CalendarView::Month => anchor.year() == today.year() && anchor.month() == today.month(),
        CalendarView::Week => {
            WeekTimeline::window(anchor, week_start).start
                == WeekTimeline::window(today, week_start).start
        }
        CalendarView::Day | CalendarView::Agenda => anchor == today,
    }
}

#[must_use]
pub fn locale_default_week_start_and_24h(locale: Option<&str>) -> (WeekStartPref, bool) {
    let is_us_english = locale.is_some_and(|raw| {
        let trimmed = raw.trim();
        trimmed.starts_with("en_US") || trimmed.starts_with("en-US")
    });
    if is_us_english {
        (WeekStartPref::Sunday, false)
    } else {
        (WeekStartPref::Monday, true)
    }
}

pub fn load_from_disk() -> (CalendarPreferences, Option<String>) {
    let Some(path) = default_config_path() else {
        return (CalendarPreferences::default(), None);
    };
    if !path.exists() {
        let mut prefs = CalendarPreferences::default();
        let locale = std::env::var("LC_TIME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| std::env::var("LANG").ok());
        let (week_start, use_24h) = locale_default_week_start_and_24h(locale.as_deref());
        prefs.week_start = week_start;
        prefs.use_24h = use_24h;
        return (prefs, None);
    }
    match fs::read_to_string(&path).and_then(|raw| {
        toml::from_str::<CalendarPreferences>(&raw)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
    }) {
        Ok(prefs) => (prefs, None),
        Err(err) => (
            CalendarPreferences::default(),
            Some(format!("Could not read {}: {err}", path.display())),
        ),
    }
}

#[derive(Clone, Copy)]
pub struct PreferencesService {
    state: RwSignal<CalendarPreferences, LocalStorage>,
    path: StoredValue<Option<PathBuf>, LocalStorage>,
}

impl PreferencesService {
    pub fn new(initial: CalendarPreferences, path: Option<PathBuf>) -> Self {
        Self {
            state: RwSignal::new_local(initial),
            path: StoredValue::new_local(path),
        }
    }

    pub fn signal(self) -> RwSignal<CalendarPreferences, LocalStorage> {
        self.state
    }

    pub fn snapshot(self) -> CalendarPreferences {
        self.state.get_untracked()
    }

    pub fn edit(self, f: impl FnOnce(&mut CalendarPreferences)) {
        let prev = self.state.get_untracked();
        let mut next = prev.clone();
        f(&mut next);
        if next == prev {
            return;
        }
        self.apply_appearance(&prev, &next);
        self.state.set(next.clone());
        self.persist(&next);
    }

    fn apply_appearance(self, prev: &CalendarPreferences, next: &CalendarPreferences) {
        let Some(gds) = Gds::try_current() else {
            return;
        };
        if next.appearance != prev.appearance {
            if let Err(error) = gds.appearance().theme().apply(&next.appearance) {
                notifications::error(format!("Theme update failed: {error}"));
            } else {
                gds.appearance()
                    .theme()
                    .configure_hot_reload(next.appearance.clone());
            }
        }
        if next.font != prev.font
            && let Err(error) = gds.appearance().typography().apply(&next.font)
        {
            notifications::error(format!("Font update failed: {error}"));
        }
        if next.animations_enabled != prev.animations_enabled {
            gds.appearance()
                .motion()
                .set_enabled(next.animations_enabled.unwrap_or(true));
        }
        if next.language != prev.language {
            let resolved = next.language.unwrap_or_else(Language::detect);
            if let Ok(catalog) = crate::shared::catalog(resolved) {
                gds.i18n().install_catalog(catalog);
            }
        }
    }

    fn persist(self, prefs: &CalendarPreferences) {
        let Some(path) = self.path.get_value() else {
            return;
        };
        let Ok(encoded) = toml::to_string_pretty(prefs) else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&path, encoded);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).expect("valid date")
    }

    #[test]
    fn right_pane_tab_serde_and_defaults() {
        let legacy: CalendarPreferences =
            toml::from_str("inspector_open = true\ntasks_dock_open = true\n")
                .expect("legacy TOML parses");
        assert_eq!(legacy.right_pane_tab, RightPaneTab::Details);
        assert!(legacy.inspector_open);
        assert!(legacy.tasks_dock_open);

        let tasks: CalendarPreferences =
            toml::from_str("right_pane_tab = \"tasks\"\n").expect("tasks tab TOML parses");
        assert_eq!(tasks.right_pane_tab, RightPaneTab::Tasks);
    }

    #[test]
    fn date_in_same_period_year_and_month() {
        let today = d(2026, 12, 13);
        assert!(date_in_same_period(
            d(2026, 1, 1),
            today,
            CalendarView::Year,
            WeekStart::Monday
        ));
        assert!(!date_in_same_period(
            d(2027, 1, 1),
            today,
            CalendarView::Year,
            WeekStart::Monday
        ));
        assert!(date_in_same_period(
            d(2026, 12, 1),
            today,
            CalendarView::Month,
            WeekStart::Monday
        ));
        assert!(date_in_same_period(
            d(2026, 12, 31),
            today,
            CalendarView::Month,
            WeekStart::Sunday
        ));
        assert!(!date_in_same_period(
            d(2026, 11, 30),
            today,
            CalendarView::Month,
            WeekStart::Monday
        ));
        assert!(!date_in_same_period(
            d(2025, 12, 13),
            today,
            CalendarView::Month,
            WeekStart::Monday
        ));
    }

    #[test]
    fn date_in_same_period_week_respects_week_start_and_year_boundary() {
        // 2026-12-13 is Sunday; 2026-12-07 is Monday; 2026-12-14 is Monday.
        let sun = d(2026, 12, 13);
        assert!(date_in_same_period(
            d(2026, 12, 7),
            sun,
            CalendarView::Week,
            WeekStart::Monday
        ));
        assert!(!date_in_same_period(
            d(2026, 12, 14),
            sun,
            CalendarView::Week,
            WeekStart::Monday
        ));
        assert!(!date_in_same_period(
            d(2026, 12, 12),
            sun,
            CalendarView::Week,
            WeekStart::Sunday
        ));
        assert!(date_in_same_period(
            d(2026, 12, 19),
            sun,
            CalendarView::Week,
            WeekStart::Sunday
        ));
        // Cross-year week: 2026-12-28 (Mon) .. 2027-01-03 (Sun)
        assert!(date_in_same_period(
            d(2026, 12, 28),
            d(2027, 1, 3),
            CalendarView::Week,
            WeekStart::Monday
        ));
        assert!(!date_in_same_period(
            d(2026, 12, 28),
            d(2027, 1, 3),
            CalendarView::Week,
            WeekStart::Sunday
        ));
    }

    #[test]
    fn date_in_same_period_day_and_agenda() {
        let today = d(2026, 12, 13);
        for view in [CalendarView::Day, CalendarView::Agenda] {
            assert!(date_in_same_period(today, today, view, WeekStart::Monday));
            assert!(!date_in_same_period(
                d(2026, 12, 12),
                today,
                view,
                WeekStart::Monday
            ));
            assert!(!date_in_same_period(
                d(2026, 12, 14),
                today,
                view,
                WeekStart::Monday
            ));
        }
    }
}
