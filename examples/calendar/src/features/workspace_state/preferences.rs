//! Persisted calendar preferences (`$XDG_CONFIG_HOME/gds/app/calendar/settings.toml`).

use std::{fs, path::PathBuf};

use chrono_tz::Tz;
use gds::{
    app::Gds,
    appearance::{theme, typography},
    i18n::Language,
    ui::notifications,
};
use serde::{Deserialize, Serialize};
use zgui::prelude::*;

use crate::{entities::WeekStart, shared::time::parse_tz};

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
    pub display_tz: String,
    pub secondary_tz: Option<String>,
    pub show_secondary_tz_gutter: bool,
    pub default_reminder_min: Option<i64>,
    pub show_declined: bool,
    pub user_email: String,
    pub inspector_open: bool,
    pub sidebar_collapsed: Option<bool>,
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
            display_tz: "Asia/Shanghai".to_owned(),
            secondary_tz: Some("UTC".to_owned()),
            show_secondary_tz_gutter: true,
            default_reminder_min: Some(15),
            show_declined: false,
            user_email: "atlas@gds.dev".to_owned(),
            inspector_open: true,
            sidebar_collapsed: None,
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

pub fn load_from_disk() -> (CalendarPreferences, Option<String>) {
    let Some(path) = default_config_path() else {
        return (CalendarPreferences::default(), None);
    };
    if !path.exists() {
        return (CalendarPreferences::default(), None);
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
