//! Wayland status bar JSON snapshot (`--status-json`) matching the Waybar, DankMaterialShell,
//! and Noctalia custom-module contract (`text`, `alt`, `tooltip`, `class`, `percentage`).
use super::model::{EventStatus, OccurrenceSpan};
use super::recurrence::EventOccurrence;
use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

/// Events starting within this lead time surface with [`StatusBarClass::Imminent`].
const IMMINENT_LEAD_MINUTES: i64 = 15;
/// Keep bar labels crisp on compact Wayland panels.
const MAX_SUMMARY_CHARS: usize = 28;

/// CSS class / state key consumed by Waybar, DankMaterialShell, and Noctalia modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StatusBarClass {
    InProgress,
    Imminent,
    Upcoming,
    Clear,
}

impl StatusBarClass {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "in-progress",
            Self::Imminent => "imminent",
            Self::Upcoming => "upcoming",
            Self::Clear => "clear",
        }
    }
}

/// Single-line JSON payload emitted by `gds-calendar --status-json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusBarSnapshot {
    pub text: String,
    pub alt: String,
    pub tooltip: String,
    pub class: StatusBarClass,
    pub percentage: u8,
}

impl StatusBarSnapshot {
    /// Builds a bar snapshot from expanded occurrences covering at least today in `display`.
    #[must_use]
    pub fn build(occurrences: &[EventOccurrence], display: Tz, now: DateTime<Utc>) -> Self {
        let now_local = now.with_timezone(&display);
        let today = now_local.date_naive();

        let mut all_day_today: Vec<&EventOccurrence> = Vec::new();
        let mut timed_today: Vec<(&EventOccurrence, DateTime<Utc>, DateTime<Utc>)> = Vec::new();

        for occ in occurrences {
            if occ.event.status == EventStatus::Cancelled || !occ.span.covers(today) {
                continue;
            }
            match occ.span {
                OccurrenceSpan::AllDay { .. } => all_day_today.push(occ),
                OccurrenceSpan::Timed { start, end } => {
                    timed_today.push((occ, start.with_timezone(&Utc), end.with_timezone(&Utc)));
                }
            }
        }
        timed_today.sort_by(|a, b| {
            (a.1, a.2, a.0.event.summary.as_str()).cmp(&(b.1, b.2, b.0.event.summary.as_str()))
        });

        let in_progress: Vec<_> = timed_today
            .iter()
            .filter(|(_, start, end)| *start <= now && now < *end)
            .copied()
            .collect();
        let upcoming: Vec<_> = timed_today
            .iter()
            .filter(|(_, start, _)| *start > now)
            .copied()
            .collect();
        let completed_count = timed_today.iter().filter(|(_, _, end)| *end <= now).count();

        let tooltip = build_tooltip(today, &all_day_today, &timed_today, display, now);

        if let Some((occ, start, end)) = in_progress.first().copied() {
            let total_secs = (end - start).num_seconds().max(1);
            let elapsed_secs = (now - start).num_seconds().clamp(0, total_secs);
            let pct = u8::try_from((elapsed_secs * 100) / total_secs).unwrap_or(100);
            let mins_left = ((end - now).num_seconds() + 59) / 60;
            let text = format!(
                "{} · {} left",
                truncate_summary(&occ.event.summary),
                format_compact_duration(mins_left.max(1)),
            );
            return Self {
                text,
                alt: StatusBarClass::InProgress.as_str().to_owned(),
                tooltip,
                class: StatusBarClass::InProgress,
                percentage: pct,
            };
        }

        if let Some((occ, start, _)) = upcoming.first().copied() {
            let delta = start - now;
            let mins_until = (delta.num_seconds() + 59) / 60;
            if delta <= Duration::minutes(IMMINENT_LEAD_MINUTES) {
                let lead_secs = IMMINENT_LEAD_MINUTES * 60;
                let elapsed = (lead_secs - delta.num_seconds()).clamp(0, lead_secs);
                let pct = u8::try_from((elapsed * 100) / lead_secs).unwrap_or(100);
                let text = format!(
                    "In {} · {}",
                    format_compact_duration(mins_until.max(1)),
                    truncate_summary(&occ.event.summary),
                );
                return Self {
                    text,
                    alt: StatusBarClass::Imminent.as_str().to_owned(),
                    tooltip,
                    class: StatusBarClass::Imminent,
                    percentage: pct,
                };
            }
            let local_start = start.with_timezone(&display);
            let total = timed_today.len().max(1);
            let pct = u8::try_from((completed_count * 100) / total).unwrap_or(0);
            let text = format!(
                "{} {}",
                local_start.format("%H:%M"),
                truncate_summary(&occ.event.summary),
            );
            return Self {
                text,
                alt: StatusBarClass::Upcoming.as_str().to_owned(),
                tooltip,
                class: StatusBarClass::Upcoming,
                percentage: pct,
            };
        }

        if let Some(first_all_day) = all_day_today.first() {
            let extra = all_day_today.len().saturating_sub(1);
            let text = if extra > 0 {
                format!(
                    "{} (+{extra})",
                    truncate_summary(&first_all_day.event.summary)
                )
            } else {
                truncate_summary(&first_all_day.event.summary)
            };
            return Self {
                text,
                alt: StatusBarClass::Upcoming.as_str().to_owned(),
                tooltip,
                class: StatusBarClass::Upcoming,
                percentage: 100,
            };
        }

        Self {
            text: "Clear today".to_owned(),
            alt: StatusBarClass::Clear.as_str().to_owned(),
            tooltip,
            class: StatusBarClass::Clear,
            percentage: 100,
        }
    }

    /// Single-line JSON object suitable for Waybar / DankMaterialShell `exec` stdout.
    #[must_use]
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| {
            r#"{"text":"Clear today","alt":"clear","tooltip":"","class":"clear","percentage":100}"#
                .to_owned()
        })
    }

    /// Pretty-printed JSON representation for CLI inspection.
    #[must_use]
    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| self.to_json())
    }
}

fn build_tooltip(
    today: chrono::NaiveDate,
    all_day: &[&EventOccurrence],
    timed: &[(&EventOccurrence, DateTime<Utc>, DateTime<Utc>)],
    display: Tz,
    now: DateTime<Utc>,
) -> String {
    let mut lines = vec![format!(
        "{} ({})",
        today.format("%A, %b %-d, %Y"),
        display.name()
    )];
    if all_day.is_empty() && timed.is_empty() {
        lines.push("No remaining events today.".to_owned());
        return lines.join("\n");
    }
    for occ in all_day {
        lines.push(format!("All day  {}", occ.event.summary));
    }
    for (occ, start, end) in timed {
        let s = start.with_timezone(&display).format("%H:%M");
        let e = end.with_timezone(&display).format("%H:%M");
        let marker = if *start <= now && now < *end {
            "▶ "
        } else if *end <= now {
            "✓ "
        } else {
            "• "
        };
        let mut line = format!("{marker}{s}–{e}  {}", occ.event.summary);
        if !occ.event.location.is_empty() {
            line.push_str(&format!(" @ {}", occ.event.location));
        }
        lines.push(line);
    }
    lines.join("\n")
}

fn truncate_summary(summary: &str) -> String {
    let trimmed = summary.trim();
    if trimmed.is_empty() {
        return "(Untitled)".to_owned();
    }
    let count = trimmed.chars().count();
    if count <= MAX_SUMMARY_CHARS {
        return trimmed.to_owned();
    }
    let head: String = trimmed.chars().take(MAX_SUMMARY_CHARS - 1).collect();
    format!("{head}…")
}

fn format_compact_duration(minutes: i64) -> String {
    if minutes < 60 {
        format!("{minutes}m")
    } else if minutes % 60 == 0 {
        format!("{}h", minutes / 60)
    } else {
        format!("{}h{}m", minutes / 60, minutes % 60)
    }
}
