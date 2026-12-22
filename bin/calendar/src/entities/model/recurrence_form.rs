//! Structured builder and parser for custom RFC 5545 / RFC 7529 (`RSCALE`) `RRULE` values.

use chrono::NaiveDate;

use super::super::rscale::{RscaleCalendar, SkipPolicy};
use super::rule::{RecurrenceRule, RuleError, Until, parse_until};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CustomFreq {
    Daily,
    #[default]
    Weekly,
    Monthly,
    Yearly,
}

impl CustomFreq {
    #[must_use]
    pub const fn as_ical(self) -> &'static str {
        match self {
            Self::Daily => "DAILY",
            Self::Weekly => "WEEKLY",
            Self::Monthly => "MONTHLY",
            Self::Yearly => "YEARLY",
        }
    }

    #[must_use]
    pub fn from_ical(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "DAILY" => Some(Self::Daily),
            "WEEKLY" => Some(Self::Weekly),
            "MONTHLY" => Some(Self::Monthly),
            "YEARLY" => Some(Self::Yearly),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CustomEnd {
    #[default]
    Never,
    Count(u32),
    Until(NaiveDate),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomRecurrenceForm {
    pub freq: CustomFreq,
    pub interval: u16,
    pub weekdays: Vec<String>,
    pub month_day: Option<u8>,
    pub monthly_ordinal: Option<(i8, String)>,
    pub month: Option<u8>,
    pub leap_month: bool,
    pub rscale: RscaleCalendar,
    pub skip: SkipPolicy,
    pub end: CustomEnd,
}

impl Default for CustomRecurrenceForm {
    fn default() -> Self {
        Self {
            freq: CustomFreq::Weekly,
            interval: 1,
            weekdays: Vec::new(),
            month_day: None,
            monthly_ordinal: None,
            month: None,
            leap_month: false,
            rscale: RscaleCalendar::Gregorian,
            skip: SkipPolicy::Backward,
            end: CustomEnd::Never,
        }
    }
}

impl CustomRecurrenceForm {
    /// Formats the form as an RFC 5545 / RFC 7529 `RRULE` value (without the `RRULE:` prefix).
    /// When `rscale` is non-Gregorian, `RSCALE` and `SKIP` are emitted first per RFC 7529 §4.
    #[must_use]
    pub fn to_rrule_string(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.rscale.is_non_gregorian() {
            parts.push(format!("RSCALE={}", self.rscale.as_ical()));
            parts.push(format!("SKIP={}", self.skip.as_ical()));
        }
        parts.push(format!("FREQ={}", self.freq.as_ical()));
        if self.interval > 1 {
            parts.push(format!("INTERVAL={}", self.interval));
        }
        match self.freq {
            CustomFreq::Daily => {}
            CustomFreq::Weekly => {
                let days: Vec<String> = self
                    .weekdays
                    .iter()
                    .map(|d| d.trim().to_ascii_uppercase())
                    .filter(|d| !d.is_empty())
                    .collect();
                if !days.is_empty() {
                    parts.push(format!("BYDAY={}", days.join(",")));
                }
            }
            CustomFreq::Monthly => {
                if let Some((ord, ref day)) = self.monthly_ordinal {
                    let norm = day.trim().to_ascii_uppercase();
                    if !norm.is_empty() {
                        parts.push(format!("BYDAY={ord}{norm}"));
                    }
                } else if let Some(d) = self.month_day {
                    parts.push(format!("BYMONTHDAY={}", d.clamp(1, 31)));
                }
            }
            CustomFreq::Yearly => {
                if let Some(m) = self.month {
                    let clamped = m.clamp(1, 13);
                    if self.leap_month && self.rscale.is_non_gregorian() {
                        parts.push(format!("BYMONTH={clamped}L"));
                    } else {
                        parts.push(format!("BYMONTH={clamped}"));
                    }
                }
                if let Some(d) = self.month_day {
                    parts.push(format!("BYMONTHDAY={}", d.clamp(1, 31)));
                }
            }
        }
        match self.end {
            CustomEnd::Never => {}
            CustomEnd::Count(n) => {
                parts.push(format!("COUNT={}", n.max(1)));
            }
            CustomEnd::Until(date) => {
                parts.push(format!("UNTIL={}T235959Z", date.format("%Y%m%d")));
            }
        }
        parts.join(";")
    }

    /// Parses the serialized form into a validated [`RecurrenceRule`].
    ///
    /// # Errors
    ///
    /// Returns [`RuleError`] if the generated `RRULE` is rejected by RFC 5545 / RFC 7529 checks.
    pub fn to_rule(&self) -> Result<RecurrenceRule, RuleError> {
        self.to_rrule_string().parse()
    }

    /// Populates a form from an existing [`RecurrenceRule`], preserving RFC 7529 and ordinal fields.
    #[must_use]
    pub fn from_rule(rule: &RecurrenceRule) -> Self {
        let mut form = Self::default();
        if let Some(scale) = rule
            .part("RSCALE")
            .and_then(|s| RscaleCalendar::parse(s).ok())
        {
            form.rscale = scale;
        }
        if let Some(skip) = rule.part("SKIP").and_then(|s| SkipPolicy::parse(s).ok()) {
            form.skip = skip;
        }
        if let Some(freq) = rule.part("FREQ").and_then(CustomFreq::from_ical) {
            form.freq = freq;
        }
        if let Some(interval) = rule.part("INTERVAL").and_then(|v| v.parse::<u16>().ok()) {
            form.interval = interval.max(1);
        }
        if let Some(byday) = rule.part("BYDAY") {
            for token in byday.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let upper = token.to_ascii_uppercase();
                let split_idx = upper
                    .find(|c: char| c.is_ascii_alphabetic())
                    .unwrap_or(upper.len());
                if form.freq == CustomFreq::Monthly && split_idx > 0 && split_idx < upper.len() {
                    if let Ok(ord) = upper[..split_idx].parse::<i8>() {
                        form.monthly_ordinal = Some((ord, upper[split_idx..].to_owned()));
                    }
                } else {
                    form.weekdays.push(upper[split_idx..].to_owned());
                }
            }
        }
        if let Some(bymonth) = rule.part("BYMONTH").and_then(|s| s.split(',').next()) {
            let upper = bymonth.trim().to_ascii_uppercase();
            let (digits, is_leap) = match upper.strip_suffix('L') {
                Some(prefix) => (prefix, true),
                None => (upper.as_str(), false),
            };
            if let Ok(m) = digits.parse::<u8>() {
                form.month = Some(m.clamp(1, 13));
                form.leap_month = is_leap && form.rscale.is_non_gregorian();
            }
        }
        if let Some(day) = rule
            .part("BYMONTHDAY")
            .and_then(|s| s.split(',').next())
            .and_then(|v| v.trim().parse::<u8>().ok())
        {
            form.month_day = Some(day.clamp(1, 31));
        }
        if let Some(count) = rule.part("COUNT").and_then(|v| v.parse::<u32>().ok()) {
            form.end = CustomEnd::Count(count.max(1));
        } else if let Some(until) = rule.part("UNTIL").and_then(parse_until) {
            let date = match until {
                Until::Date(d) => d,
                Until::Floating(dt) => dt.date(),
                Until::Utc(dt) => dt.date_naive(),
            };
            form.end = CustomEnd::Until(date);
        }
        form
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::recurrence::{DateWindow, EventOccurrence};
    use super::super::{CalendarEvent, CalendarId, EventTiming, EventUid, RecurrenceSpec};
    use super::*;
    use chrono::NaiveDate;
    use std::str::FromStr;
    use std::sync::Arc;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).expect("valid date")
    }

    #[test]
    fn custom_recurrence_form_roundtrips_standard_and_rscale_rules() {
        // 1. Weekly interval + weekdays + COUNT
        let weekly = CustomRecurrenceForm {
            freq: CustomFreq::Weekly,
            interval: 2,
            weekdays: vec!["MO".to_owned(), "WE".to_owned(), "FR".to_owned()],
            end: CustomEnd::Count(6),
            ..CustomRecurrenceForm::default()
        };
        assert_eq!(
            weekly.to_rrule_string(),
            "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE,FR;COUNT=6"
        );
        let weekly_rule = weekly.to_rule().expect("valid weekly rule");
        assert_eq!(CustomRecurrenceForm::from_rule(&weekly_rule), weekly);

        // 2. Monthly ordinals: 2TU and -1FR
        for ord in [(2, "TU"), (-1, "FR")] {
            let monthly = CustomRecurrenceForm {
                freq: CustomFreq::Monthly,
                monthly_ordinal: Some((ord.0, ord.1.to_owned())),
                end: CustomEnd::Until(d(2027, 6, 30)),
                ..CustomRecurrenceForm::default()
            };
            let rule = monthly.to_rule().expect("valid monthly ordinal rule");
            assert!(rule.as_str().contains(&format!("BYDAY={}{}", ord.0, ord.1)));
            assert_eq!(CustomRecurrenceForm::from_rule(&rule), monthly);
        }

        // 3. RFC 7529 Chinese leap month rule (RSCALE & SKIP emitted first)
        let chinese = CustomRecurrenceForm {
            freq: CustomFreq::Yearly,
            month: Some(5),
            month_day: Some(15),
            leap_month: true,
            rscale: RscaleCalendar::Chinese,
            skip: SkipPolicy::Backward,
            ..CustomRecurrenceForm::default()
        };
        assert_eq!(
            chinese.to_rrule_string(),
            "RSCALE=CHINESE;SKIP=BACKWARD;FREQ=YEARLY;BYMONTH=5L;BYMONTHDAY=15"
        );
        let rscale_rule = chinese.to_rule().expect("valid rscale rule");
        assert_eq!(CustomRecurrenceForm::from_rule(&rscale_rule), chinese);

        let mut ev = CalendarEvent::new(
            EventUid::from_str("rscale-form-test@gds.dev").expect("uid"),
            CalendarId::from_str("work").expect("cal"),
            "Leap Month Observance",
            EventTiming::AllDay {
                start: d(2025, 7, 25),
                end_exclusive: d(2025, 7, 26),
            },
        );
        ev.recurrence = Some(RecurrenceSpec {
            rule: Some(rscale_rule),
            rdates: Vec::new(),
            exdates: Vec::new(),
        });
        let occs = EventOccurrence::expand(
            &[Arc::new(ev)],
            DateWindow::new(d(2025, 1, 1), d(2028, 1, 1)),
            chrono_tz::UTC,
        );
        assert!(!occs.is_empty());
    }
}
