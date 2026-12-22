//! RFC 7529 non-Gregorian recurrence rules (`RSCALE`, `SKIP`, leap-month `BYMONTH`),
//! three-step expansion via ICU4X (`icu_calendar`), and cloud compatibility `RDATE` fallback.

mod expand;
#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use expand::{expand_rscale_for_cloud_fallback, expand_rscale_keys};

use super::model::rule::{RuleError, Until, parse_until};
use icu_calendar::{AnyCalendar, AnyCalendarKind, types::Month};
use std::fmt;

/// Default horizon for [`expand_rscale_for_cloud_fallback`] when pre-expanding non-Gregorian
/// recurrence rules into concrete Gregorian `RDATE` entries for non-RFC-7529 servers.
pub const DEFAULT_CLOUD_FALLBACK_YEARS: u32 = 5;

/// RFC 7529 / CLDR calendar system selected by `RSCALE=...`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RscaleCalendar {
    Gregorian,
    Chinese,
    Hebrew,
    Islamic,
    Japanese,
    Persian,
}

impl RscaleCalendar {
    /// Parses an RFC 7529 / CLDR `RSCALE` token (case-insensitive).
    ///
    /// # Errors
    ///
    /// Returns [`RuleError::Invalid`] for unsupported calendar identifiers.
    pub fn parse(raw: &str) -> Result<Self, RuleError> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "GREGORIAN" | "GREGORY" => Ok(Self::Gregorian),
            "CHINESE" => Ok(Self::Chinese),
            "HEBREW" => Ok(Self::Hebrew),
            "ISLAMIC" | "ISLAMIC-CIVIL" | "ISLAMIC-TBLA" | "ISLAMIC-UMALQURA" | "HIJRI" => {
                Ok(Self::Islamic)
            }
            "JAPANESE" => Ok(Self::Japanese),
            "PERSIAN" => Ok(Self::Persian),
            _ => Err(RuleError::Invalid(format!("unsupported RSCALE={raw}"))),
        }
    }

    #[must_use]
    pub const fn as_ical(self) -> &'static str {
        match self {
            Self::Gregorian => "GREGORIAN",
            Self::Chinese => "CHINESE",
            Self::Hebrew => "HEBREW",
            Self::Islamic => "ISLAMIC",
            Self::Japanese => "JAPANESE",
            Self::Persian => "PERSIAN",
        }
    }

    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Gregorian => "Gregorian",
            Self::Chinese => "Chinese lunar",
            Self::Hebrew => "Hebrew",
            Self::Islamic => "Islamic",
            Self::Japanese => "Japanese",
            Self::Persian => "Persian",
        }
    }

    #[must_use]
    pub const fn is_non_gregorian(self) -> bool {
        !matches!(self, Self::Gregorian)
    }

    #[must_use]
    pub fn to_any_calendar(self) -> AnyCalendar {
        let kind = match self {
            Self::Gregorian => AnyCalendarKind::Gregorian,
            Self::Chinese => AnyCalendarKind::Chinese,
            Self::Hebrew => AnyCalendarKind::Hebrew,
            Self::Islamic => AnyCalendarKind::HijriTabularTypeIIFriday,
            Self::Japanese => AnyCalendarKind::Japanese,
            Self::Persian => AnyCalendarKind::Persian,
        };
        AnyCalendar::new(kind)
    }
}

/// RFC 7529 `SKIP` policy controlling missing leap months and invalid day-of-month dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SkipPolicy {
    #[default]
    Omit,
    Backward,
    Forward,
}

impl SkipPolicy {
    /// Parses an RFC 7529 `SKIP` policy token (case-insensitive).
    ///
    /// # Errors
    ///
    /// Returns [`RuleError::Invalid`] if the value is not `OMIT`, `BACKWARD`, or `FORWARD`.
    pub fn parse(raw: &str) -> Result<Self, RuleError> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "OMIT" => Ok(Self::Omit),
            "BACKWARD" => Ok(Self::Backward),
            "FORWARD" => Ok(Self::Forward),
            _ => Err(RuleError::Invalid(format!("invalid SKIP={raw}"))),
        }
    }

    #[must_use]
    pub const fn as_ical(self) -> &'static str {
        match self {
            Self::Omit => "OMIT",
            Self::Backward => "BACKWARD",
            Self::Forward => "FORWARD",
        }
    }
}

/// RFC 7529 `BYMONTH` entry supporting the optional `L` leap-month suffix (e.g., `5L`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RscaleMonth {
    pub number: u8,
    pub is_leap: bool,
}

impl RscaleMonth {
    /// Parses one `BYMONTH` entry such as `"5"`, `"05"`, or `"5L"`.
    ///
    /// # Errors
    ///
    /// Returns [`RuleError::Invalid`] on malformed tokens or out-of-range month numbers.
    pub fn parse(raw: &str) -> Result<Self, RuleError> {
        let upper = raw.trim().to_ascii_uppercase();
        let (digits, is_leap) = match upper.strip_suffix('L') {
            Some(prefix) => (prefix, true),
            None => (upper.as_str(), false),
        };
        let number: u8 = digits
            .parse()
            .map_err(|_| RuleError::Invalid(format!("invalid BYMONTH entry {raw:?}")))?;
        if !(1..=13).contains(&number) {
            return Err(RuleError::Invalid(format!("BYMONTH out of range: {raw:?}")));
        }
        Ok(Self { number, is_leap })
    }

    #[must_use]
    pub const fn to_icu_month(self) -> Month {
        if self.is_leap {
            Month::leap(self.number)
        } else {
            Month::new(self.number)
        }
    }
}

impl fmt::Display for RscaleMonth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_leap {
            write!(f, "{}L", self.number)
        } else {
            write!(f, "{}", self.number)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RscaleFreq {
    Yearly,
    Monthly,
    Weekly,
    Daily,
}

/// Parsed RFC 7529 recurrence rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RscaleRule {
    pub rscale: RscaleCalendar,
    pub skip: SkipPolicy,
    pub freq: RscaleFreq,
    pub interval: u32,
    pub bymonth: Vec<RscaleMonth>,
    pub bymonthday: Vec<i8>,
    pub count: Option<u32>,
    pub until: Option<Until>,
}

impl RscaleRule {
    /// Parses and validates an RFC 7529 `RRULE` value (without the `RRULE:` prefix).
    ///
    /// # Errors
    ///
    /// Rejects `SKIP` without `RSCALE`, missing/unsupported `FREQ`, invalid leap-month tokens on
    /// Gregorian rules, `COUNT` combined with `UNTIL`, or out-of-range numeric parts.
    pub fn parse(raw: &str) -> Result<Self, RuleError> {
        let mut rscale: Option<RscaleCalendar> = None;
        let mut skip: Option<SkipPolicy> = None;
        let mut freq: Option<RscaleFreq> = None;
        let mut interval = 1u32;
        let mut bymonth = Vec::new();
        let mut bymonthday = Vec::new();
        let mut count = None;
        let mut until = None;

        for entry in raw.split(';').filter(|e| !e.trim().is_empty()) {
            let Some((k, v)) = entry.split_once('=') else {
                return Err(RuleError::Invalid(format!("malformed part {entry:?}")));
            };
            let key = k.trim().to_ascii_uppercase();
            let val = v.trim();
            match key.as_str() {
                "RSCALE" => rscale = Some(RscaleCalendar::parse(val)?),
                "SKIP" => skip = Some(SkipPolicy::parse(val)?),
                "FREQ" => {
                    freq = Some(match val.to_ascii_uppercase().as_str() {
                        "YEARLY" => RscaleFreq::Yearly,
                        "MONTHLY" => RscaleFreq::Monthly,
                        "WEEKLY" => RscaleFreq::Weekly,
                        "DAILY" => RscaleFreq::Daily,
                        _ => return Err(RuleError::Invalid(format!("unsupported FREQ={val}"))),
                    });
                }
                "INTERVAL" => {
                    let parsed: u32 = val
                        .parse()
                        .map_err(|_| RuleError::Invalid(format!("invalid INTERVAL={val}")))?;
                    if parsed == 0 {
                        return Err(RuleError::Invalid("INTERVAL must be >= 1".to_owned()));
                    }
                    interval = parsed;
                }
                "BYMONTH" => {
                    for item in val.split(',') {
                        bymonth.push(RscaleMonth::parse(item)?);
                    }
                }
                "BYMONTHDAY" => {
                    for item in val.split(',') {
                        let parsed: i8 = item.trim().parse().map_err(|_| {
                            RuleError::Invalid(format!("invalid BYMONTHDAY={item}"))
                        })?;
                        if parsed == 0 || !(-31..=31).contains(&parsed) {
                            return Err(RuleError::Invalid(format!(
                                "BYMONTHDAY out of range: {parsed}"
                            )));
                        }
                        bymonthday.push(parsed);
                    }
                }
                "COUNT" => {
                    let parsed: u32 = val
                        .parse()
                        .map_err(|_| RuleError::Invalid(format!("invalid COUNT={val}")))?;
                    if parsed == 0 {
                        return Err(RuleError::Invalid("COUNT must be >= 1".to_owned()));
                    }
                    count = Some(parsed);
                }
                "UNTIL" => {
                    let upper = val.to_ascii_uppercase();
                    until = Some(
                        parse_until(&upper)
                            .ok_or_else(|| RuleError::Invalid(format!("UNTIL={val}")))?,
                    );
                }
                _ => {}
            }
        }

        let Some(rscale) = rscale else {
            if skip.is_some() {
                return Err(RuleError::Invalid(
                    "SKIP requires RSCALE (RFC 7529)".to_owned(),
                ));
            }
            return Err(RuleError::Invalid("missing RSCALE".to_owned()));
        };
        let Some(freq) = freq else {
            return Err(RuleError::MissingFrequency);
        };
        if !rscale.is_non_gregorian() && bymonth.iter().any(|m| m.is_leap) {
            return Err(RuleError::Invalid(
                "leap month suffix L is invalid for RSCALE=GREGORIAN".to_owned(),
            ));
        }
        if count.is_some() && until.is_some() {
            return Err(RuleError::Invalid(
                "COUNT and UNTIL must not both be specified".to_owned(),
            ));
        }

        Ok(Self {
            rscale,
            skip: skip.unwrap_or(SkipPolicy::Omit),
            freq,
            interval,
            bymonth,
            bymonthday,
            count,
            until,
        })
    }
}
