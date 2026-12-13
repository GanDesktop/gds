//! RFC 5545 §3.3.10 `RRULE` value kept as normalized text, validated once by the `rrule` crate.
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RuleError {
    #[error("recurrence rule is empty")]
    Empty,
    #[error("recurrence rule is longer than {max} bytes", max = RecurrenceRule::MAX_LEN)]
    TooLong,
    #[error("recurrence rule has no FREQ part")]
    MissingFrequency,
    #[error("invalid recurrence rule: {0}")]
    Invalid(String),
}

/// Validated `RRULE` value such as `FREQ=WEEKLY;BYDAY=MO,WE`, without the `RRULE:` prefix.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RecurrenceRule(String);

impl RecurrenceRule {
    const MAX_LEN: usize = 512;

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Value of one `KEY=VALUE` part (`part("FREQ") == Some("WEEKLY")`).
    #[must_use]
    pub fn part(&self, key: &str) -> Option<&str> {
        self.0.split(';').find_map(|entry| {
            entry
                .split_once('=')
                .filter(|(k, _)| *k == key)
                .map(|(_, v)| v)
        })
    }

    /// The same rule with `COUNT`/`UNTIL` replaced by `UNTIL=<until>` (an RFC 5545 date or
    /// date-time literal). Used to end a series before a "this and following" split.
    #[must_use]
    pub fn ending_at(&self, until: &str) -> Self {
        let mut parts: Vec<String> = self
            .0
            .split(';')
            .filter(|entry| !entry.starts_with("UNTIL=") && !entry.starts_with("COUNT="))
            .map(str::to_owned)
            .collect();
        parts.push(format!("UNTIL={until}"));
        Self(parts.join(";"))
    }

    /// Short English description for recurrence badges ("Every weekday", "Every 2 weeks on Mon").
    #[must_use]
    pub fn describe(&self) -> String {
        let interval = self
            .part("INTERVAL")
            .and_then(|i| i.parse::<u32>().ok())
            .unwrap_or(1);
        let days: Vec<&str> = self
            .part("BYDAY")
            .map(|list| list.split(',').filter_map(weekday_label).collect())
            .unwrap_or_default();
        let unit = match self.part("FREQ") {
            Some("SECONDLY") => "second",
            Some("MINUTELY") => "minute",
            Some("HOURLY") => "hour",
            Some("DAILY") => "day",
            Some("WEEKLY") => "week",
            Some("MONTHLY") => "month",
            _ => "year",
        };
        let weekdays = ["Mon", "Tue", "Wed", "Thu", "Fri"];
        let mut text = if interval == 1 && unit == "week" && days == weekdays {
            "Every weekday".to_owned()
        } else if interval == 1 {
            match unit {
                "day" => "Daily".to_owned(),
                "week" => "Weekly".to_owned(),
                "month" => "Monthly".to_owned(),
                "year" => "Yearly".to_owned(),
                other => format!("Every {other}"),
            }
        } else {
            format!("Every {interval} {unit}s")
        };
        if !days.is_empty() && text != "Every weekday" {
            text.push_str(" on ");
            text.push_str(&days.join(", "));
        }
        if let Some(count) = self.part("COUNT") {
            text.push_str(&format!(", {count} times"));
        } else if let Some(until) = self.part("UNTIL").and_then(|u| u.get(..8))
            && let Ok(date) = chrono::NaiveDate::parse_from_str(until, "%Y%m%d")
        {
            text.push_str(&format!(", until {}", date.format("%b %-d, %Y")));
        }
        text
    }
}

fn weekday_label(entry: &str) -> Option<&'static str> {
    // Ordinal prefixes (`1MO`, `-1FR`) keep their weekday for the short badge text.
    let day = entry.trim_start_matches(|c: char| c == '+' || c == '-' || c.is_ascii_digit());
    Some(match day {
        "MO" => "Mon",
        "TU" => "Tue",
        "WE" => "Wed",
        "TH" => "Thu",
        "FR" => "Fri",
        "SA" => "Sat",
        "SU" => "Sun",
        _ => return None,
    })
}

impl FromStr for RecurrenceRule {
    type Err = RuleError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        let s = s.strip_prefix("RRULE:").unwrap_or(s);
        if s.is_empty() {
            return Err(RuleError::Empty);
        }
        if s.len() > Self::MAX_LEN {
            return Err(RuleError::TooLong);
        }
        let normalized = s
            .split(';')
            .filter(|entry| !entry.is_empty())
            .map(str::to_ascii_uppercase)
            .collect::<Vec<_>>()
            .join(";");
        let rule = Self(normalized);
        if rule.part("FREQ").is_none() {
            return Err(RuleError::MissingFrequency);
        }
        // UNTIL may be a DATE or a floating/UTC DATE-TIME; expansion rebinds it to the DTSTART
        // zone, so only the remaining parts need the crate's syntax check here.
        let without_until: Vec<&str> = rule
            .0
            .split(';')
            .filter(|entry| !entry.starts_with("UNTIL="))
            .collect();
        without_until
            .join(";")
            .parse::<rrule::RRule<rrule::Unvalidated>>()
            .map_err(|e| RuleError::Invalid(e.to_string()))?;
        if let Some(until) = rule.part("UNTIL") {
            parse_until(until).ok_or_else(|| RuleError::Invalid(format!("UNTIL={until}")))?;
        }
        Ok(rule)
    }
}

/// `UNTIL` literal: `YYYYMMDD`, `YYYYMMDDTHHMMSS`, or `YYYYMMDDTHHMMSSZ`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Until {
    Date(chrono::NaiveDate),
    Floating(chrono::NaiveDateTime),
    Utc(chrono::DateTime<chrono::Utc>),
}

pub(crate) fn parse_until(value: &str) -> Option<Until> {
    if let Some(utc) = value.strip_suffix('Z') {
        return chrono::NaiveDateTime::parse_from_str(utc, "%Y%m%dT%H%M%S")
            .ok()
            .map(|dt| Until::Utc(dt.and_utc()));
    }
    if value.len() == 8 {
        return chrono::NaiveDate::parse_from_str(value, "%Y%m%d")
            .ok()
            .map(Until::Date);
    }
    chrono::NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S")
        .ok()
        .map(Until::Floating)
}

impl fmt::Display for RecurrenceRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
