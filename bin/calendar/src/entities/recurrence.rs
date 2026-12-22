//! Expansion of single and recurring events into concrete occurrences for a date window.
//!
//! Keeps `AllDay`, `Floating`, `UTC`, and `Zoned` times distinct and expands `RRULE` in the event's
//! own timezone (RFC 5545 §3.3.10) before display conversion so wall-clock times survive DST shifts.
//! `EXDATE` removes instances and `RECURRENCE-ID` overrides replace them.
#[cfg(test)]
mod tests;

use super::model::rule::{Until, parse_until};
use super::model::{CalendarEvent, EventTiming, OccurrenceKey, OccurrenceSpan, resolve_local};
use chrono::{DateTime, Days, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Half-open range of display-zone calendar days `[start, end_exclusive)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DateWindow {
    pub start: NaiveDate,
    pub end_exclusive: NaiveDate,
}

impl DateWindow {
    /// Window covering `start..end_exclusive`; an inverted range collapses to empty at `start`.
    #[must_use]
    pub fn new(start: NaiveDate, end_exclusive: NaiveDate) -> Self {
        Self {
            start,
            end_exclusive: end_exclusive.max(start),
        }
    }

    #[must_use]
    pub fn single_day(day: NaiveDate) -> Self {
        Self::new(day, day.succ_opt().unwrap_or(day))
    }

    /// `days` consecutive days starting at `start`.
    #[must_use]
    pub fn days_from(start: NaiveDate, days: u64) -> Self {
        Self::new(
            start,
            start.checked_add_days(Days::new(days)).unwrap_or(start),
        )
    }

    #[must_use]
    pub fn contains(&self, day: NaiveDate) -> bool {
        self.start <= day && day < self.end_exclusive
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.start >= self.end_exclusive
    }

    /// Every day in the window, in order.
    pub fn days(&self) -> impl Iterator<Item = NaiveDate> + use<> {
        let end = self.end_exclusive;
        self.start.iter_days().take_while(move |d| *d < end)
    }

    #[must_use]
    pub fn overlaps(&self, span: &OccurrenceSpan) -> bool {
        span.first_day() < self.end_exclusive && span.last_day() >= self.start
    }
}

/// One concrete instance of an event in the display zone. `event` is the component that defines
/// it: the master for regular instances, or the `RECURRENCE-ID` override that replaced one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventOccurrence {
    pub event: Arc<CalendarEvent>,
    /// Original start identifying this instance within its series (stable across reschedules).
    pub key: OccurrenceKey,
    pub span: OccurrenceSpan,
}

/// Upper bound of instances generated per recurring event per window; protects the UI thread
/// from hostile rules such as `FREQ=SECONDLY`.
pub(super) const MAX_INSTANCES_PER_EVENT: u16 = 2048;

impl EventOccurrence {
    /// Expands `events` (masters and overrides, any collection) into occurrences overlapping
    /// `window`, sorted by start (all-day first on the same day), then summary. Rules that fail
    /// to expand degrade to their first instance rather than hiding the event.
    #[must_use]
    pub fn expand(events: &[Arc<CalendarEvent>], window: DateWindow, display: Tz) -> Vec<Self> {
        let mut overridden: HashMap<&str, HashSet<OccurrenceKey>> = HashMap::new();
        for event in events {
            if let Some(key) = event.recurrence_id {
                overridden
                    .entry(event.uid.as_str())
                    .or_default()
                    .insert(key);
            }
        }
        let mut out = Vec::new();
        for event in events {
            if let Some(key) = event.recurrence_id {
                push_if_visible(&mut out, event, key, event.timing.in_zone(display), window);
                continue;
            }
            let Some(spec) = &event.recurrence else {
                push_if_visible(
                    &mut out,
                    event,
                    event.timing.key(),
                    event.timing.in_zone(display),
                    window,
                );
                continue;
            };
            let skipped = overridden.get(event.uid.as_str());
            let exdates: HashSet<OccurrenceKey> = spec.exdates.iter().copied().collect();
            let mut keys = instance_keys(event, window);
            // RFC 5545 §3.8.5.3: DTSTART is always the first instance, even off-rule.
            keys.push(event.timing.key());
            keys.extend(spec.rdates.iter().copied());
            keys.sort();
            keys.dedup();
            for key in keys {
                if exdates.contains(&key) || skipped.is_some_and(|s| s.contains(&key)) {
                    continue;
                }
                let Some(timing) = event.timing.shifted_to(key) else {
                    continue;
                };
                push_if_visible(&mut out, event, key, timing.in_zone(display), window);
            }
        }
        out.sort_by(|a, b| {
            let rank = |o: &Self| {
                (
                    o.span.start_utc(display),
                    !matches!(o.span, OccurrenceSpan::AllDay { .. }),
                )
            };
            (
                a.span.first_day(),
                rank(a).1,
                rank(a).0,
                &a.event.summary,
                a.event.uid.as_str(),
            )
                .cmp(&(
                    b.span.first_day(),
                    rank(b).1,
                    rank(b).0,
                    &b.event.summary,
                    b.event.uid.as_str(),
                ))
        });
        out
    }

    #[must_use]
    pub fn is_recurring(&self) -> bool {
        self.event.is_recurring() || self.event.is_override()
    }
}

fn push_if_visible(
    out: &mut Vec<EventOccurrence>,
    event: &Arc<CalendarEvent>,
    key: OccurrenceKey,
    span: OccurrenceSpan,
    window: DateWindow,
) {
    if window.overlaps(&span) {
        out.push(EventOccurrence {
            event: Arc::clone(event),
            key,
            span,
        });
    }
}

/// The frame recurrence runs in: wall-clock of an IANA zone, or naive wall time carried in UTC
/// for all-day, floating, and unresolvable custom-`VTIMEZONE` events.
#[derive(Clone, Copy)]
enum Frame {
    Zone(Tz),
    /// Naive wall clock; `offset_seconds` converts back to an instant for zoned events whose
    /// custom zone has no IANA equivalent (DST rules of such zones are not re-applied).
    Naive {
        offset_seconds: Option<i32>,
    },
}

impl Frame {
    fn rrule_tz(self) -> rrule::Tz {
        match self {
            Self::Zone(tz) => rrule::Tz::Tz(tz),
            Self::Naive { .. } => rrule::Tz::UTC,
        }
    }

    fn at(self, wall: NaiveDateTime) -> DateTime<rrule::Tz> {
        let tz = self.rrule_tz();
        match self {
            Self::Zone(zone) => resolve_local(zone, wall).with_timezone(&tz),
            Self::Naive { .. } => tz.from_utc_datetime(&wall),
        }
    }
}

fn instance_keys(event: &CalendarEvent, window: DateWindow) -> Vec<OccurrenceKey> {
    let first = event.timing.key();
    let Some(rule) = event
        .recurrence
        .as_ref()
        .and_then(|spec| spec.rule.as_ref())
    else {
        return vec![first];
    };
    if rule.rscale().is_some() {
        return match super::rscale::RscaleRule::parse(rule.as_str()) {
            Ok(parsed) => super::rscale::expand_rscale_keys(event, &parsed, window),
            Err(_) => vec![first],
        };
    }
    let (frame, start_wall) = match &event.timing {
        EventTiming::AllDay { start, .. } => (
            Frame::Naive {
                offset_seconds: None,
            },
            start.and_time(NaiveTime::MIN),
        ),
        EventTiming::Floating { start, .. } => (
            Frame::Naive {
                offset_seconds: None,
            },
            *start,
        ),
        EventTiming::Zoned { start, .. } => match event.timing.zone() {
            Some(zone) => (Frame::Zone(zone), start.with_timezone(&zone).naive_local()),
            None => (
                Frame::Naive {
                    offset_seconds: Some(start.offset().local_minus_utc()),
                },
                start.naive_local(),
            ),
        },
    };
    let dtstart = frame.at(start_wall);
    let mut parts = Vec::new();
    let mut until = None;
    for part in rule.as_str().split(';') {
        match part.strip_prefix("UNTIL=") {
            Some(value) => until = parse_until(value),
            None => parts.push(part),
        }
    }
    let Ok(unvalidated) = parts.join(";").parse::<rrule::RRule<rrule::Unvalidated>>() else {
        return vec![first];
    };
    let unvalidated = match until {
        Some(bound) => {
            let wall = match bound {
                // A DATE bound includes every instance starting on that day.
                Until::Date(day) => frame
                    .at(day.and_time(NaiveTime::MIN) + chrono::Duration::days(1)
                        - chrono::Duration::seconds(1)),
                Until::Floating(wall) => frame.at(wall),
                Until::Utc(at) => match frame {
                    Frame::Zone(_) => at.with_timezone(&rrule::Tz::UTC),
                    Frame::Naive { offset_seconds } => {
                        let local = at.naive_utc()
                            + chrono::Duration::seconds(i64::from(offset_seconds.unwrap_or(0)));
                        frame.at(local)
                    }
                },
            };
            if wall < dtstart {
                return vec![first];
            }
            unvalidated.until(wall.with_timezone(&rrule::Tz::UTC))
        }
        None => unvalidated,
    };
    let Ok(validated) = unvalidated.validate(dtstart) else {
        return vec![first];
    };
    // Slack covers the event duration plus the widest zone offset between frame and display.
    let duration_days = u64::try_from(event.timing.duration().num_days()).unwrap_or(0);
    let after_day = window
        .start
        .checked_sub_days(Days::new(duration_days + 2))
        .unwrap_or(window.start);
    let before_day = window
        .end_exclusive
        .checked_add_days(Days::new(2))
        .unwrap_or(window.end_exclusive);
    let result = rrule::RRuleSet::new(dtstart)
        .rrule(validated)
        .after(frame.at(after_day.and_time(NaiveTime::MIN)))
        .before(frame.at(before_day.and_time(NaiveTime::MIN)))
        .all(MAX_INSTANCES_PER_EVENT);
    result
        .dates
        .into_iter()
        .map(|instance| match (&event.timing, frame) {
            (EventTiming::AllDay { .. }, _) => OccurrenceKey::Date(instance.naive_utc().date()),
            (EventTiming::Floating { .. }, _) => OccurrenceKey::Floating(instance.naive_utc()),
            (EventTiming::Zoned { .. }, Frame::Zone(_)) => {
                OccurrenceKey::Instant(instance.with_timezone(&Utc))
            }
            (EventTiming::Zoned { .. }, Frame::Naive { offset_seconds }) => OccurrenceKey::Instant(
                (instance.naive_utc()
                    - chrono::Duration::seconds(i64::from(offset_seconds.unwrap_or(0))))
                .and_utc(),
            ),
        })
        .collect()
}
