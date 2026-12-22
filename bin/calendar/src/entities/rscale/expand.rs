//! Three-step RFC 7529 expansion and cloud compatibility `RDATE` pre-expansion.

use super::super::model::rule::Until;
use super::super::model::{CalendarEvent, EventTiming, OccurrenceKey, resolve_local};
use super::super::recurrence::{DateWindow, MAX_INSTANCES_PER_EVENT};
use super::{RscaleFreq, RscaleRule, SkipPolicy};
use chrono::{Datelike as _, Days, Duration, NaiveDate, NaiveTime, Utc};
use chrono_tz::Tz;
use icu_calendar::{
    AnyCalendar, Date, Iso, Ref,
    options::{DateFromFieldsOptions, Overflow},
    types::{DateFields, Month, MonthInfo, RataDie},
};

const MAX_ITERATIONS: usize = 10_000;

fn reject_options() -> DateFromFieldsOptions {
    let mut opts = DateFromFieldsOptions::default();
    opts.overflow = Some(Overflow::Reject);
    opts
}

#[derive(Clone, Copy)]
enum SeedFrame {
    AllDay,
    Floating(NaiveTime),
    Zoned {
        zone: Tz,
        time: NaiveTime,
    },
    NaiveOffset {
        offset_seconds: i32,
        time: NaiveTime,
    },
}

impl SeedFrame {
    fn key_for_date(self, date: NaiveDate) -> OccurrenceKey {
        match self {
            Self::AllDay => OccurrenceKey::Date(date),
            Self::Floating(time) => OccurrenceKey::Floating(date.and_time(time)),
            Self::Zoned { zone, time } => {
                OccurrenceKey::Instant(resolve_local(zone, date.and_time(time)).with_timezone(&Utc))
            }
            Self::NaiveOffset {
                offset_seconds,
                time,
            } => OccurrenceKey::Instant(
                (date.and_time(time) - Duration::seconds(i64::from(offset_seconds))).and_utc(),
            ),
        }
    }

    fn seed_date(timing: &EventTiming) -> (NaiveDate, Self) {
        match timing {
            EventTiming::AllDay { start, .. } => (*start, Self::AllDay),
            EventTiming::Floating { start, .. } => (start.date(), Self::Floating(start.time())),
            EventTiming::Zoned { start, .. } => match timing.zone() {
                Some(zone) => {
                    let local = start.with_timezone(&zone).naive_local();
                    (
                        local.date(),
                        Self::Zoned {
                            zone,
                            time: local.time(),
                        },
                    )
                }
                None => {
                    let local = start.naive_local();
                    (
                        local.date(),
                        Self::NaiveOffset {
                            offset_seconds: start.offset().local_minus_utc(),
                            time: local.time(),
                        },
                    )
                }
            },
        }
    }

    fn exceeds_until(self, key: OccurrenceKey, until: Until) -> bool {
        match (key, until) {
            (OccurrenceKey::Date(d), Until::Date(u)) => d > u,
            (OccurrenceKey::Date(d), Until::Floating(u)) => d > u.date(),
            (OccurrenceKey::Date(d), Until::Utc(u)) => d > u.date_naive(),
            (OccurrenceKey::Floating(dt), Until::Date(u)) => dt.date() > u,
            (OccurrenceKey::Floating(dt), Until::Floating(u)) => dt > u,
            (OccurrenceKey::Floating(dt), Until::Utc(u)) => dt > u.naive_utc(),
            (OccurrenceKey::Instant(at), Until::Date(u)) => {
                let d = match self {
                    Self::Zoned { zone, .. } => at.with_timezone(&zone).date_naive(),
                    Self::NaiveOffset { offset_seconds, .. } => {
                        (at + Duration::seconds(i64::from(offset_seconds))).date_naive()
                    }
                    Self::AllDay | Self::Floating(_) => at.date_naive(),
                };
                d > u
            }
            (OccurrenceKey::Instant(at), Until::Floating(u)) => {
                let local = match self {
                    Self::Zoned { zone, .. } => at.with_timezone(&zone).naive_local(),
                    Self::NaiveOffset { offset_seconds, .. } => {
                        (at + Duration::seconds(i64::from(offset_seconds))).naive_utc()
                    }
                    Self::AllDay | Self::Floating(_) => at.naive_utc(),
                };
                local > u
            }
            (OccurrenceKey::Instant(at), Until::Utc(u)) => at > u,
        }
    }
}

/// Three-step RFC 7529 recurrence expansion:
/// 1. Convert Gregorian `DTSTART` seed into the target `icu_calendar` calendar.
/// 2. Iterate target-calendar cycles applying `BYMONTH` (including leap `L`), `BYMONTHDAY`, and `SKIP`.
/// 3. Convert matched dates back to Gregorian `NaiveDate` and reconstruct `OccurrenceKey`s.
#[must_use]
pub fn expand_rscale_keys(
    event: &CalendarEvent,
    rule: &RscaleRule,
    window: DateWindow,
) -> Vec<OccurrenceKey> {
    let first = event.timing.key();
    let (seed_date, frame) = SeedFrame::seed_date(&event.timing);
    let Some(seed_iso) = to_icu_iso(seed_date) else {
        return vec![first];
    };
    let cal = rule.rscale.to_any_calendar();
    let seed_cal = seed_iso.to_calendar(Ref(&cal));
    let seed_year = seed_cal.year().extended_year();
    let seed_month = seed_cal.month().to_input();
    let seed_day = seed_cal.day_of_month().0;

    let duration_days = u64::try_from(event.timing.duration().num_days()).unwrap_or(0);
    let after_day = window
        .start
        .checked_sub_days(Days::new(duration_days + 2))
        .unwrap_or(window.start);
    let before_day = window
        .end_exclusive
        .checked_add_days(Days::new(2))
        .unwrap_or(window.end_exclusive);

    let max_year = before_day.year().saturating_add(2);
    let mut emitted = Vec::new();
    let mut total_count = 0u32;
    let mut dtstart_counted = false;
    let limit = usize::from(MAX_INSTANCES_PER_EVENT);

    match rule.freq {
        RscaleFreq::Yearly => {
            let months: Vec<Month> = if rule.bymonth.is_empty() {
                vec![seed_month]
            } else {
                rule.bymonth.iter().map(|m| m.to_icu_month()).collect()
            };
            let days: Vec<i8> = if rule.bymonthday.is_empty() {
                vec![i8::try_from(seed_day).unwrap_or(1)]
            } else {
                rule.bymonthday.clone()
            };
            let mut year = seed_year;
            let step = i32::try_from(rule.interval).unwrap_or(1).max(1);
            for _ in 0..MAX_ITERATIONS {
                if year > max_year || emitted.len() >= limit {
                    break;
                }
                let mut candidates = Vec::new();
                for &month in &months {
                    for &day in &days {
                        if let Some(iso) = resolve_target_date(&cal, year, month, day, rule.skip)
                            && let Some(greg) = from_icu_iso(iso)
                            && greg >= seed_date
                        {
                            candidates.push(greg);
                        }
                    }
                }
                candidates.sort();
                candidates.dedup();
                if push_candidates(
                    &candidates,
                    seed_date,
                    frame,
                    rule,
                    after_day,
                    before_day,
                    limit,
                    &mut dtstart_counted,
                    &mut total_count,
                    &mut emitted,
                ) {
                    break;
                }
                year = year.saturating_add(step);
            }
        }
        RscaleFreq::Monthly => {
            let days: Vec<i8> = if rule.bymonthday.is_empty() {
                vec![i8::try_from(seed_day).unwrap_or(1)]
            } else {
                rule.bymonthday.clone()
            };
            let mut cursor_year = seed_year;
            let mut cursor_ordinal = seed_cal.month().ordinal;
            let step = usize::try_from(rule.interval).unwrap_or(1).max(1);
            for _ in 0..MAX_ITERATIONS {
                if cursor_year > max_year || emitted.len() >= limit {
                    break;
                }
                if let Some((month_info, dim)) =
                    ordinal_month_info(&cal, cursor_year, cursor_ordinal)
                {
                    let month_matches = rule.bymonth.is_empty()
                        || rule.bymonth.iter().any(|m| {
                            m.number == month_info.number()
                                && m.is_leap == month_info.to_input().is_leap()
                        });
                    if month_matches {
                        let mut candidates = Vec::new();
                        for &day in &days {
                            if let Some(iso) = resolve_day_in_month(
                                &cal,
                                cursor_year,
                                month_info.to_input(),
                                dim,
                                day,
                                rule.skip,
                            ) && let Some(greg) = from_icu_iso(iso)
                                && greg >= seed_date
                            {
                                candidates.push(greg);
                            }
                        }
                        candidates.sort();
                        candidates.dedup();
                        if push_candidates(
                            &candidates,
                            seed_date,
                            frame,
                            rule,
                            after_day,
                            before_day,
                            limit,
                            &mut dtstart_counted,
                            &mut total_count,
                            &mut emitted,
                        ) {
                            break;
                        }
                    }
                }
                let Some((ny, no)) =
                    advance_ordinal_months(&cal, cursor_year, cursor_ordinal, step)
                else {
                    break;
                };
                cursor_year = ny;
                cursor_ordinal = no;
            }
        }
        RscaleFreq::Weekly | RscaleFreq::Daily => {
            let stride = match rule.freq {
                RscaleFreq::Weekly => u64::from(rule.interval).saturating_mul(7),
                RscaleFreq::Daily => u64::from(rule.interval),
                _ => 1,
            }
            .max(1);
            let mut cur = seed_date;
            for _ in 0..MAX_ITERATIONS {
                if cur >= before_day || emitted.len() >= limit {
                    break;
                }
                if let Some(iso) = to_icu_iso(cur) {
                    let target = iso.to_calendar(Ref(&cal));
                    let m = target.month();
                    let month_ok = rule.bymonth.is_empty()
                        || rule.bymonth.iter().any(|rm| {
                            rm.number == m.number() && rm.is_leap == m.to_input().is_leap()
                        });
                    let dom = target.day_of_month().0;
                    let dim = target.days_in_month();
                    let day_ok = rule.bymonthday.is_empty()
                        || rule.bymonthday.iter().any(|&bd| {
                            if bd > 0 {
                                u8::try_from(bd).ok() == Some(dom)
                            } else {
                                let off = bd.unsigned_abs();
                                off <= dim && (dim - off + 1) == dom
                            }
                        });
                    if month_ok
                        && day_ok
                        && push_candidates(
                            &[cur],
                            seed_date,
                            frame,
                            rule,
                            after_day,
                            before_day,
                            limit,
                            &mut dtstart_counted,
                            &mut total_count,
                            &mut emitted,
                        )
                    {
                        break;
                    }
                }
                let Some(next) = cur.checked_add_days(Days::new(stride)) else {
                    break;
                };
                cur = next;
            }
        }
    }

    emitted
}

#[allow(clippy::too_many_arguments)]
fn push_candidates(
    candidates: &[NaiveDate],
    seed_date: NaiveDate,
    frame: SeedFrame,
    rule: &RscaleRule,
    after_day: NaiveDate,
    before_day: NaiveDate,
    limit: usize,
    dtstart_counted: &mut bool,
    total_count: &mut u32,
    emitted: &mut Vec<OccurrenceKey>,
) -> bool {
    for &greg in candidates {
        let key = frame.key_for_date(greg);
        if let Some(until) = rule.until
            && frame.exceeds_until(key, until)
        {
            return true;
        }
        if let Some(max_count) = rule.count {
            if !*dtstart_counted {
                if greg > seed_date {
                    // RFC 5545 §3.8.5.3: off-rule DTSTART counts as occurrence #1.
                    *dtstart_counted = true;
                    *total_count += 1;
                } else if greg == seed_date {
                    *dtstart_counted = true;
                }
            }
            if *total_count >= max_count {
                return true;
            }
            *total_count += 1;
        }
        if greg >= before_day {
            return true;
        }
        if greg >= after_day {
            emitted.push(key);
            if emitted.len() >= limit {
                return true;
            }
        }
    }
    false
}

/// Pre-expands a non-Gregorian `RSCALE` recurring event into concrete Gregorian `RDATE` keys
/// for the next `years` years (stripping the `RSCALE` `RRULE` while preserving `EXDATE`) so
/// servers without RFC 7529 support render identical dates.
#[must_use]
pub fn expand_rscale_for_cloud_fallback(event: &CalendarEvent, years: u32) -> CalendarEvent {
    let mut out = event.clone();
    let Some(spec) = out.recurrence.as_mut() else {
        return out;
    };
    let Some(rule_str) = spec.rule.as_ref().map(|r| r.as_str().to_owned()) else {
        return out;
    };
    let Ok(parsed) = RscaleRule::parse(&rule_str) else {
        return out;
    };
    if !parsed.rscale.is_non_gregorian() {
        return out;
    }

    let (seed_date, _) = SeedFrame::seed_date(&event.timing);
    let target_year = seed_date
        .year()
        .saturating_add(i32::try_from(years).unwrap_or(5));
    let end_exclusive = NaiveDate::from_ymd_opt(target_year, seed_date.month(), seed_date.day())
        .or_else(|| NaiveDate::from_ymd_opt(target_year, seed_date.month(), 28))
        .unwrap_or(seed_date);
    let window = DateWindow::new(seed_date, end_exclusive);
    let seed_key = event.timing.key();
    let frame_zone = event.timing.zone().unwrap_or(chrono_tz::UTC);

    let mut rdates: Vec<OccurrenceKey> = expand_rscale_keys(event, &parsed, window)
        .into_iter()
        .filter(|key| {
            let day = key.date_in(frame_zone);
            *key != seed_key && day >= seed_date && day < end_exclusive
        })
        .collect();
    rdates.extend(spec.rdates.iter().copied());
    rdates.sort();
    rdates.dedup();
    rdates.retain(|k| *k != seed_key);

    spec.rule = None;
    spec.rdates = rdates;
    out.raw_ics = None;
    out
}

fn to_icu_iso(date: NaiveDate) -> Option<Date<Iso>> {
    Date::try_new_iso(
        date.year(),
        u8::try_from(date.month()).ok()?,
        u8::try_from(date.day()).ok()?,
    )
    .ok()
}

fn from_icu_iso(date: Date<Iso>) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(
        date.year().extended_year(),
        u32::from(date.month().ordinal),
        u32::from(date.day_of_month().0),
    )
}

fn probe_month_days(cal: &AnyCalendar, year: i32, month: Month) -> Option<u8> {
    let mut fields = DateFields::default();
    fields.extended_year = Some(year);
    fields.month = Some(month);
    fields.day = Some(1);
    Date::try_from_fields(fields, reject_options(), Ref(cal))
        .ok()
        .map(|d| d.days_in_month())
}

fn ordinal_month_info(cal: &AnyCalendar, year: i32, ordinal: u8) -> Option<(MonthInfo, u8)> {
    let mut fields = DateFields::default();
    fields.extended_year = Some(year);
    fields.ordinal_month = Some(ordinal);
    fields.day = Some(1);
    let date = Date::try_from_fields(fields, reject_options(), Ref(cal)).ok()?;
    Some((date.month(), date.days_in_month()))
}

fn months_in_calendar_year(cal: &AnyCalendar, year: i32) -> Option<u8> {
    let mut fields = DateFields::default();
    fields.extended_year = Some(year);
    fields.ordinal_month = Some(1);
    fields.day = Some(1);
    Date::try_from_fields(fields, reject_options(), Ref(cal))
        .ok()
        .map(|d| d.months_in_year())
}

fn advance_ordinal_months(
    cal: &AnyCalendar,
    mut year: i32,
    mut ordinal: u8,
    mut remaining: usize,
) -> Option<(i32, u8)> {
    while remaining > 0 {
        let count = months_in_calendar_year(cal, year)?;
        if ordinal < count {
            ordinal += 1;
        } else {
            year = year.saturating_add(1);
            ordinal = 1;
        }
        remaining -= 1;
    }
    Some((year, ordinal))
}

fn resolve_target_date(
    cal: &AnyCalendar,
    year: i32,
    month: Month,
    day: i8,
    skip: SkipPolicy,
) -> Option<Date<Iso>> {
    let (resolved_year, resolved_month, dim) = if let Some(dim) = probe_month_days(cal, year, month)
    {
        (year, month, dim)
    } else if month.is_leap() {
        match skip {
            SkipPolicy::Omit => return None,
            SkipPolicy::Backward => {
                let fallback = Month::new(month.number());
                let dim = probe_month_days(cal, year, fallback)?;
                (year, fallback, dim)
            }
            SkipPolicy::Forward => {
                let (ny, nm) = if month.number() < 12 {
                    (year, Month::new(month.number() + 1))
                } else {
                    (year.saturating_add(1), Month::new(1))
                };
                let dim = probe_month_days(cal, ny, nm)?;
                (ny, nm, dim)
            }
        }
    } else {
        return None;
    };
    resolve_day_in_month(cal, resolved_year, resolved_month, dim, day, skip)
}

fn resolve_day_in_month(
    cal: &AnyCalendar,
    year: i32,
    month: Month,
    dim: u8,
    day: i8,
    skip: SkipPolicy,
) -> Option<Date<Iso>> {
    let build = |d: u8| {
        let mut fields = DateFields::default();
        fields.extended_year = Some(year);
        fields.month = Some(month);
        fields.day = Some(d);
        Date::try_from_fields(fields, reject_options(), Ref(cal)).ok()
    };

    if day > 0 {
        let target_day = u8::try_from(day).ok()?;
        if target_day <= dim {
            return build(target_day).map(|d| d.to_calendar(Iso));
        }
        return match skip {
            SkipPolicy::Omit => None,
            SkipPolicy::Backward => build(dim).map(|d| d.to_calendar(Iso)),
            SkipPolicy::Forward => {
                let last = build(dim)?;
                let next_rd = RataDie::new(last.to_rata_die().to_i64_date() + 1);
                Some(Date::from_rata_die(next_rd, Iso))
            }
        };
    }

    let offset = day.unsigned_abs();
    if offset <= dim {
        build(dim - offset + 1).map(|d| d.to_calendar(Iso))
    } else {
        match skip {
            SkipPolicy::Omit => None,
            SkipPolicy::Backward | SkipPolicy::Forward => build(1).map(|d| d.to_calendar(Iso)),
        }
    }
}
