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

    /// RFC 7529 `RSCALE` calendar identifier when present (e.g., `"CHINESE"`).
    #[must_use]
    pub fn rscale(&self) -> Option<&str> {
        self.part("RSCALE")
    }

    /// True when the rule specifies a non-Gregorian `RSCALE` calendar.
    #[must_use]
    pub fn is_non_gregorian(&self) -> bool {
        self.rscale()
            .and_then(|s| super::super::rscale::RscaleCalendar::parse(s).ok())
            .is_some_and(super::super::rscale::RscaleCalendar::is_non_gregorian)
    }

    /// Short English description for recurrence badges ("Every weekday", "Every 2 weeks on Mon").
    #[must_use]
    pub fn describe(&self) -> String {
        self.describe_localized(false)
    }

    /// Localized recurrence description supporting English (`zh = false`) and Simplified Chinese
    /// (`zh = true`), including RFC 7529 `RSCALE` calendar names and leap-month `BYMONTH`.
    #[must_use]
    pub fn describe_localized(&self, zh: bool) -> String {
        let interval = self
            .part("INTERVAL")
            .and_then(|i| i.parse::<u32>().ok())
            .unwrap_or(1);
        let days: Vec<&str> = self
            .part("BYDAY")
            .map(|list| {
                list.split(',')
                    .filter_map(|entry| weekday_label(entry, zh))
                    .collect()
            })
            .unwrap_or_default();
        if zh {
            return self.describe_zh(interval, &days);
        }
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
        if let Some(scale) = self
            .rscale()
            .and_then(|s| super::super::rscale::RscaleCalendar::parse(s).ok())
            && scale.is_non_gregorian()
        {
            text.push_str(&format!(" ({})", scale.display_name()));
        }
        if let Some(bymonth) = self.part("BYMONTH")
            && bymonth.contains('L')
        {
            text.push_str(&format!(", month {bymonth}"));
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

    fn describe_zh(&self, interval: u32, days: &[&str]) -> String {
        use chrono::Datelike as _;

        let unit = match self.part("FREQ") {
            Some("SECONDLY") => "秒",
            Some("MINUTELY") => "分钟",
            Some("HOURLY") => "小时",
            Some("DAILY") => "天",
            Some("WEEKLY") => "周",
            Some("MONTHLY") => "月",
            _ => "年",
        };
        let weekdays = ["周一", "周二", "周三", "周四", "周五"];
        let is_weekdays = interval == 1 && unit == "周" && days == weekdays;
        let mut text = if is_weekdays {
            "每个工作日".to_owned()
        } else if interval == 1 {
            format!("每{unit}")
        } else {
            format!("每 {interval} {unit}")
        };
        if !days.is_empty() && !is_weekdays {
            text.push('（');
            text.push_str(&days.join("、"));
            text.push('）');
        }
        if let Some(scale) = self
            .rscale()
            .and_then(|s| super::super::rscale::RscaleCalendar::parse(s).ok())
            && scale.is_non_gregorian()
        {
            let name = match scale {
                super::super::rscale::RscaleCalendar::Chinese => "农历",
                super::super::rscale::RscaleCalendar::Hebrew => "希伯来历",
                super::super::rscale::RscaleCalendar::Islamic => "伊斯兰历",
                super::super::rscale::RscaleCalendar::Japanese => "和历",
                super::super::rscale::RscaleCalendar::Persian => "波斯历",
                super::super::rscale::RscaleCalendar::Gregorian => "公历",
            };
            text.push_str(&format!("（{name}）"));
        }
        if let Some(bymonth) = self.part("BYMONTH")
            && bymonth.contains('L')
        {
            let month_num = bymonth.replace('L', "");
            text.push_str(&format!("，闰{month_num}月"));
        }
        if let Some(count) = self.part("COUNT") {
            text.push_str(&format!("，共 {count} 次"));
        } else if let Some(until) = self.part("UNTIL").and_then(|u| u.get(..8))
            && let Ok(date) = chrono::NaiveDate::parse_from_str(until, "%Y%m%d")
        {
            text.push_str(&format!(
                "，至 {}年{}月{}日",
                date.year(),
                date.month(),
                date.day()
            ));
        }
        text
    }
}

fn weekday_label(entry: &str, zh: bool) -> Option<&'static str> {
    // Ordinal prefixes (`1MO`, `-1FR`) keep their weekday for the short badge text.
    let day = entry.trim_start_matches(|c: char| c == '+' || c == '-' || c.is_ascii_digit());
    if zh {
        return Some(match day {
            "MO" => "周一",
            "TU" => "周二",
            "WE" => "周三",
            "TH" => "周四",
            "FR" => "周五",
            "SA" => "周六",
            "SU" => "周日",
            _ => return None,
        });
    }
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
        let has_rscale = rule.part("RSCALE").is_some();
        let has_skip = rule.part("SKIP").is_some();
        if has_skip && !has_rscale {
            return Err(RuleError::Invalid(
                "SKIP requires RSCALE (RFC 7529)".to_owned(),
            ));
        }
        if has_rscale {
            super::super::rscale::RscaleRule::parse(&rule.0)?;
            return Ok(rule);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_localized_supports_english_and_chinese_including_rscale() {
        let weekdays: RecurrenceRule = "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR".parse().unwrap();
        assert_eq!(weekdays.describe_localized(false), "Every weekday");
        assert_eq!(weekdays.describe_localized(true), "每个工作日");

        let biweekly: RecurrenceRule = "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,FR;COUNT=6"
            .parse()
            .unwrap();
        assert_eq!(
            biweekly.describe_localized(false),
            "Every 2 weeks on Mon, Fri, 6 times"
        );
        assert_eq!(
            biweekly.describe_localized(true),
            "每 2 周（周一、周五），共 6 次"
        );

        let lunar: RecurrenceRule = "RSCALE=CHINESE;FREQ=YEARLY;BYMONTH=5L;SKIP=OMIT"
            .parse()
            .unwrap();
        assert_eq!(
            lunar.describe_localized(false),
            "Yearly (Chinese lunar), month 5L"
        );
        assert_eq!(lunar.describe_localized(true), "每年（农历），闰5月");
    }
}
