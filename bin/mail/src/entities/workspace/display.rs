//! Device-wide reading preferences. Dates are projected from immutable UTC instants.
use super::Store;
use anyhow::{Result, ensure};
use chrono::{DateTime, FixedOffset, Local, Utc};
use chrono_tz::Tz;
use gds::{
    appearance::{theme, typography},
    i18n::Language,
    ui::time::{Format, Presentation},
};
use serde::{Deserialize, Serialize};
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Palette {
    #[default]
    System,
    Light,
    Dark,
    Contrast,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct Display {
    pub language: Option<Language>,
    pub region: Option<Language>,
    pub zone: Option<Tz>,
    pub palette: Palette,
    pub font_size: u16,
    pub dates: Format,
}
impl Default for Display {
    fn default() -> Self {
        Self {
            language: None,
            region: None,
            zone: None,
            palette: Palette::System,
            font_size: typography::DEFAULT_SIZE as u16,
            dates: Format::Relative,
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) enum Update {
    Language(Option<Language>),
    Region(Option<Language>),
    Zone(Option<Tz>),
    Palette(Palette),
    Font(u16),
    Dates(Format),
}
impl Store {
    pub(crate) fn display(&self) -> Result<Display> {
        Self::get(&self.0, "", "", "display")
    }
    pub(crate) fn update_display(&mut self, change: Update) -> Result<Display> {
        self.change("", "", "display", |v: &mut Display| {
            match change {
                Update::Language(l) => v.language = l,
                Update::Region(r) => v.region = r,
                Update::Zone(z) => v.zone = z,
                Update::Palette(p) => v.palette = p,
                Update::Dates(f) => v.dates = f,
                Update::Font(size) => {
                    ensure!(
                        (typography::MIN_SIZE as u16..=typography::MAX_SIZE as u16).contains(&size),
                        "Unsupported font size"
                    );
                    v.font_size = size;
                }
            }
            Ok(())
        })
    }
}
impl Display {
    pub fn language(self) -> Language {
        self.language.unwrap_or_else(Language::detect)
    }
    pub fn theme(self) -> theme::Appearance {
        let mut choice = theme::Appearance::default();
        if self.palette != Palette::System {
            choice.source = theme::Source::Builtin;
            match self.palette {
                Palette::Light => choice.mode = theme::ModePreference::Light,
                Palette::Dark => choice.mode = theme::ModePreference::Dark,
                Palette::Contrast => choice.builtin = theme::BuiltinTheme::HighContrast,
                Palette::System => {}
            }
        }
        choice
    }
    fn civil(self, t: SystemTime) -> DateTime<FixedOffset> {
        let utc = DateTime::<Utc>::from(t);
        match self.zone {
            Some(zone) => utc.with_timezone(&zone).fixed_offset(),
            None => utc.with_timezone(&Local).fixed_offset(),
        }
    }
    pub fn timestamp(
        self,
        format: Format,
        value: Option<SystemTime>,
        now: SystemTime,
    ) -> Presentation {
        let (date, clock) = match self.region.unwrap_or_else(|| self.language()) {
            Language::Chinese => ("%Y/%m/%d %H:%M", "%H:%M"),
            Language::English => ("%m/%d/%Y %-I:%M %p", "%-I:%M %p"),
        };
        format.presentation_in(value, now, |t| self.civil(t), date, clock)
    }
    pub fn precise(self, t: SystemTime) -> String {
        let pattern = match self.region.unwrap_or_else(|| self.language()) {
            Language::Chinese => "%Y年%-m月%-d日 %H:%M:%S %:z",
            Language::English => "%b %-d, %Y, %-I:%M:%S %p %:z",
        };
        self.civil(t).format(pattern).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    #[test]
    fn repeated_wall_clock_and_different_calendar_days() -> Result<()> {
        let d = Display {
            zone: Some(chrono_tz::America::New_York),
            region: Some(Language::English),
            ..Default::default()
        };
        let time =
            |iso: &str| -> Result<SystemTime> { Ok(DateTime::parse_from_rfc3339(iso)?.into()) };
        let early = time("2026-11-01T05:30:00Z")?;
        let late = time("2026-11-01T06:30:00Z")?;
        assert!(d.precise(early).ends_with("1:30:00 AM -04:00"));
        assert!(d.precise(late).ends_with("1:30:00 AM -05:00"));
        let other = Display {
            zone: Some("Asia/Shanghai".parse()?),
            region: Some(Language::Chinese),
            ..d
        };
        assert_eq!(other.precise(early), "2026年11月1日 13:30:00 +08:00");
        let day = time("2026-11-01T03:30:00Z")?;
        assert!(matches!(
            d.timestamp(Format::Relative, Some(day), early),
            Presentation::Yesterday { .. }
        ));
        assert!(matches!(
            other.timestamp(Format::Relative, Some(day), early),
            Presentation::Today { .. }
        ));
        let temp = tempfile::tempdir()?;
        let mut a = Store::open(temp.path())?;
        let mut b = Store::open(temp.path())?;
        a.update_display(Update::Zone(d.zone))?;
        b.update_display(Update::Font(24))?;
        assert!(a.update_display(Update::Font(200)).is_err());
        assert_eq!(
            a.display()?.zone.context("lost timezone")?,
            chrono_tz::America::New_York
        );
        assert_eq!(a.display()?.font_size, 24);
        Ok(())
    }
}
