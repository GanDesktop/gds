//! RFC 5545 §3.6.4 `VFREEBUSY` availability codec and smart meeting slot suggester.
use super::ics::read::{
    param, parse_duration, parse_utc_stamp, prop, prop_value, unfold_and_decode, validate_structure,
};
use super::ics::write::{fold_line, sanitize_inline};
use super::ics::zones::parse_datetime;
use super::ics::{IcsDocument, IcsError, PRODID};
use super::model::{CalendarEvent, EventStatus, EventUid, Participant, resolve_local};
use super::recurrence::{DateWindow, EventOccurrence};
use super::store::CalendarStore;
use chrono::{DateTime, Datelike, Duration, NaiveTime, Utc, Weekday};
use chrono_tz::Tz;
use std::collections::HashSet;
use std::str::FromStr;

/// RFC 5545 §3.2.9 `FBTYPE` classification of a busy interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum BusyType {
    #[default]
    Busy,
    BusyTentative,
    BusyUnavailable,
}

impl BusyType {
    #[must_use]
    pub fn as_ical(self) -> &'static str {
        match self {
            Self::Busy => "BUSY",
            Self::BusyTentative => "BUSY-TENTATIVE",
            Self::BusyUnavailable => "BUSY-UNAVAILABLE",
        }
    }
}

/// One UTC half-open busy interval `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BusyPeriod {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub kind: BusyType,
}

/// RFC 5545 `VFREEBUSY` report over `[window_start, window_end)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreeBusyReport {
    pub uid: EventUid,
    pub dtstamp: DateTime<Utc>,
    pub window_start: DateTime<Utc>,
    pub window_end: DateTime<Utc>,
    pub organizer: Option<Participant>,
    pub periods: Vec<BusyPeriod>,
}

impl FreeBusyReport {
    /// Derives a canonical `VFREEBUSY` report from expanded occurrences across `window`.
    #[must_use]
    pub fn from_occurrences(
        occurrences: &[EventOccurrence],
        window: DateWindow,
        display: Tz,
        now: DateTime<Utc>,
    ) -> Self {
        let window_start =
            resolve_local(display, window.start.and_time(NaiveTime::MIN)).with_timezone(&Utc);
        let window_end = resolve_local(display, window.end_exclusive.and_time(NaiveTime::MIN))
            .with_timezone(&Utc);

        let mut raw = Vec::new();
        for occ in occurrences {
            if occ.event.status == EventStatus::Cancelled {
                continue;
            }
            let start = occ.span.start_utc(display).max(window_start);
            let end = occ.span.end_utc(display).min(window_end);
            if end <= start {
                continue;
            }
            let kind = match occ.event.status {
                EventStatus::Tentative => BusyType::BusyTentative,
                EventStatus::Confirmed | EventStatus::Cancelled => BusyType::Busy,
            };
            raw.push(BusyPeriod { start, end, kind });
        }

        let periods = merge_busy_periods(raw);
        Self {
            uid: EventUid::generate(),
            dtstamp: now,
            window_start,
            window_end,
            organizer: None,
            periods,
        }
    }

    /// Serializes this report as an RFC 5545 `VCALENDAR` containing one `VFREEBUSY` component.
    #[must_use]
    pub fn to_ics(&self) -> String {
        let mut lines = vec![
            "BEGIN:VCALENDAR".to_owned(),
            "VERSION:2.0".to_owned(),
            format!("PRODID:{PRODID}"),
            "BEGIN:VFREEBUSY".to_owned(),
            format!("UID:{}", sanitize_inline(self.uid.as_str())),
            format!("DTSTAMP:{}", fmt_utc(self.dtstamp)),
            format!("DTSTART:{}", fmt_utc(self.window_start)),
            format!("DTEND:{}", fmt_utc(self.window_end)),
        ];
        if let Some(org) = &self.organizer {
            lines.push(format!(
                "ORGANIZER:mailto:{}",
                sanitize_inline(&org.address)
            ));
        }
        for period in &self.periods {
            lines.push(format!(
                "FREEBUSY;FBTYPE={}:{}/{}",
                period.kind.as_ical(),
                fmt_utc(period.start),
                fmt_utc(period.end),
            ));
        }
        lines.push("END:VFREEBUSY".to_owned());
        lines.push("END:VCALENDAR".to_owned());

        let mut out = String::new();
        for line in &lines {
            fold_line(&mut out, line);
        }
        out
    }

    /// Parses an RFC 5545 `VFREEBUSY` document from raw bytes.
    ///
    /// # Errors
    ///
    /// Fails if the payload is malformed, exceeds limits, or contains no valid `VFREEBUSY`.
    pub fn parse(bytes: &[u8]) -> Result<Self, IcsError> {
        let decoded = unfold_and_decode(bytes, None)?;
        validate_structure(&decoded)?;
        let docs = icalendar::parser::read_calendar_simple(&decoded)
            .map_err(|e| IcsError::Malformed(format!("{e:?}")))?;
        for doc in docs {
            if !doc.name.as_str().eq_ignore_ascii_case("VCALENDAR") {
                continue;
            }
            let Some(fb) = doc
                .components
                .iter()
                .find(|c| c.name.as_str().eq_ignore_ascii_case("VFREEBUSY"))
            else {
                continue;
            };
            let uid = prop_value(fb, "UID")
                .and_then(|s| EventUid::from_str(s).ok())
                .unwrap_or_else(EventUid::generate);
            let dtstamp = prop_value(fb, "DTSTAMP")
                .and_then(parse_utc_stamp)
                .unwrap_or_else(Utc::now);
            let window_start = prop_value(fb, "DTSTART")
                .and_then(parse_utc_stamp)
                .ok_or_else(|| IcsError::Malformed("VFREEBUSY missing UTC DTSTART".into()))?;
            let window_end = prop_value(fb, "DTEND")
                .and_then(parse_utc_stamp)
                .ok_or_else(|| IcsError::Malformed("VFREEBUSY missing UTC DTEND".into()))?;
            let organizer = prop(fb, "ORGANIZER").map(|p| {
                let raw = p.val.as_str().trim();
                let addr = raw
                    .get(..7)
                    .filter(|s| s.eq_ignore_ascii_case("mailto:"))
                    .map_or(raw, |_| &raw[7..]);
                Participant::new(addr)
            });

            let mut periods = Vec::new();
            for p in fb
                .properties
                .iter()
                .filter(|p| p.name.as_str().eq_ignore_ascii_case("FREEBUSY"))
            {
                let kind = match param(p, "FBTYPE").map(str::to_ascii_uppercase).as_deref() {
                    Some("BUSY-TENTATIVE") => BusyType::BusyTentative,
                    Some("BUSY-UNAVAILABLE") => BusyType::BusyUnavailable,
                    Some("FREE") => continue,
                    _ => BusyType::Busy,
                };
                for item in p.val.as_str().split(',') {
                    let Some((start_s, rhs_s)) = item.trim().split_once('/') else {
                        return Err(IcsError::Malformed(format!(
                            "invalid FREEBUSY period {item:?}"
                        )));
                    };
                    let start = parse_utc_point(start_s)?;
                    let end = if rhs_s.starts_with('P') || rhs_s.starts_with("+P") {
                        let (dur, _) = parse_duration(rhs_s)?;
                        start + dur
                    } else {
                        parse_utc_point(rhs_s)?
                    };
                    if end > start {
                        periods.push(BusyPeriod { start, end, kind });
                    }
                }
            }
            return Ok(Self {
                uid,
                dtstamp,
                window_start,
                window_end,
                organizer,
                periods: merge_busy_periods(periods),
            });
        }
        Err(IcsError::Malformed("no VFREEBUSY component found".into()))
    }
}

/// Daily working hours constraint for [`suggest_free_slots`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkHours {
    pub start: NaiveTime,
    pub end: NaiveTime,
    pub weekdays_only: bool,
}

impl Default for WorkHours {
    fn default() -> Self {
        Self {
            start: NaiveTime::from_hms_opt(9, 0, 0).unwrap_or(NaiveTime::MIN),
            end: NaiveTime::from_hms_opt(18, 0, 0).unwrap_or(NaiveTime::MIN),
            weekdays_only: true,
        }
    }
}

/// A contiguous free meeting slot in the user's display timezone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreeSlot {
    pub start: DateTime<Tz>,
    pub end: DateTime<Tz>,
    pub duration: Duration,
}

/// Finds all contiguous free intervals of at least `min_duration` inside `work_hours` across `window`.
#[must_use]
pub fn suggest_free_slots(
    occurrences: &[EventOccurrence],
    window: DateWindow,
    display: Tz,
    min_duration: Duration,
    work_hours: WorkHours,
) -> Vec<FreeSlot> {
    if min_duration <= Duration::zero() || work_hours.end <= work_hours.start {
        return Vec::new();
    }

    // Collect merged UTC busy intervals from every non-cancelled occurrence.
    let mut busy: Vec<(DateTime<Utc>, DateTime<Utc>)> = occurrences
        .iter()
        .filter(|occ| occ.event.status != EventStatus::Cancelled)
        .filter_map(|occ| {
            let s = occ.span.start_utc(display);
            let e = occ.span.end_utc(display);
            (e > s).then_some((s, e))
        })
        .collect();
    busy.sort_unstable();
    let mut merged: Vec<(DateTime<Utc>, DateTime<Utc>)> = Vec::new();
    for (s, e) in busy {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }

    let mut slots = Vec::new();
    for day in window.days() {
        if work_hours.weekdays_only && matches!(day.weekday(), Weekday::Sat | Weekday::Sun) {
            continue;
        }
        let day_start = resolve_local(display, day.and_time(work_hours.start)).with_timezone(&Utc);
        let day_end = resolve_local(display, day.and_time(work_hours.end)).with_timezone(&Utc);
        if day_end <= day_start {
            continue;
        }

        let mut cursor = day_start;
        for &(bs, be) in &merged {
            if be <= day_start {
                continue;
            }
            if bs >= day_end {
                break;
            }
            let clamped_s = bs.max(day_start);
            let clamped_e = be.min(day_end);
            if clamped_s > cursor && clamped_s - cursor >= min_duration {
                slots.push(FreeSlot {
                    start: cursor.with_timezone(&display),
                    end: clamped_s.with_timezone(&display),
                    duration: clamped_s - cursor,
                });
            }
            cursor = cursor.max(clamped_e);
        }
        if day_end > cursor && day_end - cursor >= min_duration {
            slots.push(FreeSlot {
                start: cursor.with_timezone(&display),
                end: day_end.with_timezone(&display),
                duration: day_end - cursor,
            });
        }
    }
    slots
}

fn merge_busy_periods(mut periods: Vec<BusyPeriod>) -> Vec<BusyPeriod> {
    periods.sort_by_key(|p| (p.kind, p.start, p.end));
    let mut merged: Vec<BusyPeriod> = Vec::new();
    for p in periods {
        if let Some(last) = merged.last_mut()
            && last.kind == p.kind
            && p.start <= last.end
        {
            last.end = last.end.max(p.end);
        } else {
            merged.push(p);
        }
    }
    merged.sort_by_key(|p| (p.start, p.end, p.kind));
    merged
}

fn parse_utc_point(raw: &str) -> Result<DateTime<Utc>, IcsError> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_suffix('Z')
        .ok_or_else(|| IcsError::Malformed(format!("FREEBUSY timestamp must be UTC: {raw:?}")))?;
    Ok(parse_datetime(stripped)?.and_utc())
}

fn fmt_utc(dt: DateTime<Utc>) -> String {
    dt.format("%Y%m%dT%H%M%SZ").to_string()
}

/// Detected overlap or UID collision between an imported `.ics`/`.vcs` event and existing store entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportConflict {
    pub import_uid: EventUid,
    pub conflicting_uid: EventUid,
    pub conflicting_summary: String,
    pub same_uid_update: bool,
}

/// Detects UID updates and timed-event overlaps against visible non-cancelled, opaque events in `store`.
///
/// Transparency is derived from `TRANSP:TRANSPARENT` inside each event's preserved `raw_ics`
/// component (defaulting to opaque per RFC 5545 §3.8.2.7).
#[must_use]
pub fn detect_import_conflicts(
    store: &CalendarStore,
    doc: &IcsDocument,
    zone: Tz,
) -> Vec<ImportConflict> {
    let mut conflicts = Vec::new();
    let mut seen: HashSet<(EventUid, EventUid, bool)> = HashSet::new();
    for ev in &doc.events {
        if ev.status == EventStatus::Cancelled {
            continue;
        }
        if let Some(existing) = store.find(&ev.uid, ev.recurrence_id)
            && seen.insert((ev.uid.clone(), existing.uid.clone(), true))
        {
            conflicts.push(ImportConflict {
                import_uid: ev.uid.clone(),
                conflicting_uid: existing.uid.clone(),
                conflicting_summary: existing.summary.clone(),
                same_uid_update: true,
            });
        }
        if ev.timing.is_all_day() || is_transparent(ev) {
            continue;
        }
        let span = ev.timing.in_zone(zone);
        let a_start = span.start_utc(zone);
        let a_end = span.end_utc(zone);
        let window = DateWindow::new(
            span.first_day() - Duration::days(1),
            span.last_day() + Duration::days(2),
        );
        for occ in store.occurrences(window, zone) {
            if occ.event.uid == ev.uid
                || occ.event.status == EventStatus::Cancelled
                || occ.event.timing.is_all_day()
                || is_transparent(&occ.event)
            {
                continue;
            }
            if a_start < occ.span.end_utc(zone)
                && occ.span.start_utc(zone) < a_end
                && seen.insert((ev.uid.clone(), occ.event.uid.clone(), false))
            {
                conflicts.push(ImportConflict {
                    import_uid: ev.uid.clone(),
                    conflicting_uid: occ.event.uid.clone(),
                    conflicting_summary: occ.event.summary.clone(),
                    same_uid_update: false,
                });
            }
        }
    }
    conflicts
}

fn is_transparent(event: &CalendarEvent) -> bool {
    event.raw_ics.as_deref().is_some_and(|raw| {
        raw.lines().any(|line| {
            line.trim().split_once(':').is_some_and(|(key, val)| {
                key.split(';')
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case("TRANSP"))
                    && val.trim().eq_ignore_ascii_case("TRANSPARENT")
            })
        })
    })
}
