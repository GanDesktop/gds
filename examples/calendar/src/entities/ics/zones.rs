//! RFC 5545 §§3.3.5 & 3.6.5 timezone resolution and `VTIMEZONE` generation.
//!
//! Embedded `VTIMEZONE` observances take precedence over system IANA tzdb names, matching
//! `bin/mail/src/entities/calendar/zone.rs`. Common Windows/Exchange TZIDs fall back to their
//! canonical IANA zone when no `VTIMEZONE` block is embedded.
use super::IcsError;
use chrono::{DateTime, Duration, FixedOffset, NaiveDate, NaiveDateTime, Offset, TimeZone, Utc};
use chrono_tz::{GapInfo, OffsetName, Tz};
use icalendar::parser::Component;
use rrule::{RRule, RRuleSet, Unvalidated};
use std::collections::HashMap;

pub(crate) fn parse_datetime(s: &str) -> Result<NaiveDateTime, IcsError> {
    if s.len() != 15 {
        return Err(IcsError::Malformed(format!(
            "expected YYYYMMDDTHHMMSS, got {s:?}"
        )));
    }
    NaiveDateTime::parse_from_str(s, "%Y%m%dT%H%M%S")
        .map_err(|_| IcsError::Malformed(format!("invalid date-time {s:?}")))
}

pub(super) fn parse_offset(s: &str) -> Result<FixedOffset, IcsError> {
    let split = |range: std::ops::Range<usize>| {
        s.get(range)
            .and_then(|part| part.parse::<i32>().ok())
            .ok_or_else(|| IcsError::Malformed(format!("invalid UTC offset {s:?}")))
    };
    let bytes = s.as_bytes();
    if !matches!(s.len(), 5 | 7) || !bytes[1..].iter().all(u8::is_ascii_digit) {
        return Err(IcsError::Malformed(format!("invalid UTC offset {s:?}")));
    }
    let sign = match bytes[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return Err(IcsError::Malformed(format!("invalid UTC offset {s:?}"))),
    };
    let hours = split(1..3)?;
    let minutes = split(3..5)?;
    let seconds = if s.len() == 7 { split(5..7)? } else { 0 };
    if hours > 23 || minutes > 59 || seconds > 59 {
        return Err(IcsError::Malformed(format!(
            "out-of-range UTC offset {s:?}"
        )));
    }
    FixedOffset::east_opt(sign * (3600 * hours + 60 * minutes + seconds))
        .ok_or_else(|| IcsError::Malformed(format!("invalid UTC offset {s:?}")))
}

/// Resolves an IANA name (stripping any leading `/` from Olson-style TZIDs) or a common
/// Windows/Exchange timezone display name.
pub(crate) fn resolve_iana(id: &str) -> Option<Tz> {
    let trimmed = id.trim().trim_matches('"').trim_start_matches('/');
    if let Ok(tz) = trimmed.parse::<Tz>() {
        return Some(tz);
    }
    let alias = match trimmed {
        "UTC" | "GMT" | "Etc/UTC" | "Etc/GMT" | "Coordinated Universal Time" => "UTC",
        "Pacific Standard Time" | "US/Pacific" => "America/Los_Angeles",
        "Mountain Standard Time" | "US/Mountain" => "America/Denver",
        "Central Standard Time" | "US/Central" => "America/Chicago",
        "Eastern Standard Time" | "US/Eastern" => "America/New_York",
        "GMT Standard Time" | "Europe/London" => "Europe/London",
        "W. Europe Standard Time" | "Central Europe Standard Time" | "Romance Standard Time" => {
            "Europe/Berlin"
        }
        "China Standard Time" | "Asia/Beijing" => "Asia/Shanghai",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        _ => return None,
    };
    alias.parse().ok()
}

#[derive(Clone, Copy)]
struct Change {
    at: NaiveDateTime,
    before: FixedOffset,
    after: FixedOffset,
}

struct Table {
    changes: Vec<Change>,
    through: NaiveDateTime,
}

pub(crate) struct Zones<'a> {
    definitions: HashMap<&'a str, Vec<&'a Component<'a>>>,
    tables: HashMap<String, Table>,
}

fn prop_val<'a>(c: &'a Component<'_>, name: &str) -> Option<&'a str> {
    c.properties
        .iter()
        .find(|p| p.name.as_str().eq_ignore_ascii_case(name))
        .map(|p| p.val.as_str())
}

impl<'a> Zones<'a> {
    pub(crate) fn new(doc: &'a Component<'a>) -> Self {
        let mut definitions: HashMap<&'a str, Vec<&'a Component<'a>>> = HashMap::new();
        for c in &doc.components {
            if c.name.as_str().eq_ignore_ascii_case("VTIMEZONE")
                && let Some(name) = prop_val(c, "TZID")
            {
                definitions.entry(name).or_default().push(c);
            }
        }
        Self {
            definitions,
            tables: HashMap::new(),
        }
    }

    fn table(&mut self, id: &str, wall: NaiveDateTime) -> Result<Option<&Table>, IcsError> {
        let Some(defs) = self.definitions.get(id) else {
            return Ok(None);
        };
        let [c] = defs.as_slice() else {
            return Err(IcsError::Malformed(format!(
                "duplicate VTIMEZONE for {id:?}"
            )));
        };
        if self.tables.get(id).is_none_or(|t| wall > t.through) {
            let through = wall
                .checked_add_signed(Duration::days(370))
                .ok_or_else(|| IcsError::Malformed("VTIMEZONE expansion overflow".into()))?;
            let mut changes = Vec::new();
            for rule in c.components.iter().filter(|sub| {
                sub.name.as_str().eq_ignore_ascii_case("STANDARD")
                    || sub.name.as_str().eq_ignore_ascii_case("DAYLIGHT")
            }) {
                let need = |key| {
                    prop_val(rule, key)
                        .ok_or_else(|| IcsError::Malformed(format!("VTIMEZONE missing {key}")))
                };
                let start = parse_datetime(need("DTSTART")?)?;
                let before = parse_offset(need("TZOFFSETFROM")?)?;
                let after = parse_offset(need("TZOFFSETTO")?)?;
                let make = |at| Change { at, before, after };
                changes.push(make(start));
                for p in &rule.properties {
                    if p.name.as_str().eq_ignore_ascii_case("RDATE") {
                        for item in p.val.as_str().split(',') {
                            changes.push(make(parse_datetime(item.trim())?));
                        }
                    } else if p.name.as_str().eq_ignore_ascii_case("RRULE") {
                        let mut fields = Vec::new();
                        for entry in p.val.as_str().to_ascii_uppercase().split(';') {
                            if let Some(bound) = entry.strip_prefix("UNTIL=") {
                                let utc = bound.strip_suffix('Z').ok_or_else(|| {
                                    IcsError::Malformed("VTIMEZONE UNTIL must be UTC".into())
                                })?;
                                let local =
                                    parse_datetime(utc)?.checked_add_offset(before).ok_or_else(
                                        || IcsError::Malformed("VTIMEZONE UNTIL overflow".into()),
                                    )?;
                                fields.push(format!("UNTIL={}Z", local.format("%Y%m%dT%H%M%S")));
                            } else if !entry.is_empty() {
                                fields.push(entry.to_owned());
                            }
                        }
                        let start_utc = rrule::Tz::UTC.from_utc_datetime(&start);
                        let r: RRule<Unvalidated> = fields
                            .join(";")
                            .parse()
                            .map_err(|_| IcsError::Malformed("invalid VTIMEZONE RRULE".into()))?;
                        let r = r
                            .validate(start_utc)
                            .map_err(|_| IcsError::Malformed("invalid VTIMEZONE RRULE".into()))?;
                        let times_per_day = [
                            r.get_by_hour().len(),
                            r.get_by_minute().len(),
                            r.get_by_second().len(),
                        ]
                        .into_iter()
                        .map(|n| n.max(1))
                        .fold(1usize, usize::saturating_mul);
                        if times_per_day > 64 {
                            return Err(IcsError::TooManyComponents { limit: 4096 });
                        }
                        let occurrences = RRuleSet::new(start_utc)
                            .rrule(r)
                            .before(rrule::Tz::UTC.from_utc_datetime(&through))
                            .all(2048);
                        if occurrences.limited {
                            return Err(IcsError::TooManyComponents { limit: 4096 });
                        }
                        changes.extend(occurrences.dates.into_iter().map(|d| make(d.naive_utc())));
                    }
                    if changes.len() > 4096 {
                        return Err(IcsError::TooManyComponents { limit: 4096 });
                    }
                }
            }
            if changes.is_empty() {
                return Err(IcsError::Malformed(format!("empty VTIMEZONE {id:?}")));
            }
            changes.sort_by_key(|c| c.at);
            self.tables
                .insert(id.to_owned(), Table { changes, through });
        }
        Ok(self.tables.get(id))
    }

    pub(crate) fn local(
        &mut self,
        id: &str,
        wall: NaiveDateTime,
    ) -> Result<DateTime<FixedOffset>, IcsError> {
        let offset = if let Some(table) = self.table(id, wall)? {
            let mut off = table.changes[0].before;
            for change in &table.changes {
                let gap = (change.after.local_minus_utc() - change.before.local_minus_utc()).max(0);
                let wall_after = change
                    .at
                    .checked_add_signed(Duration::seconds(i64::from(gap)))
                    .ok_or_else(|| IcsError::Malformed("VTIMEZONE gap overflow".into()))?;
                if wall < wall_after {
                    break;
                }
                off = change.after;
            }
            off
        } else {
            let tz = resolve_iana(id)
                .ok_or_else(|| IcsError::Malformed(format!("unknown time zone {id:?}")))?;
            if let Some(dt) = tz.from_local_datetime(&wall).earliest() {
                return Ok(dt.fixed_offset());
            }
            GapInfo::new(&wall, &tz)
                .and_then(|g| g.begin)
                .map(|(_, offset)| offset.fix())
                .ok_or_else(|| IcsError::Malformed(format!("unresolvable local time in {id:?}")))?
        };
        offset
            .from_local_datetime(&wall)
            .single()
            .ok_or_else(|| IcsError::Malformed(format!("cannot apply offset for {id:?}")))
    }

    pub(super) fn instant(
        &mut self,
        id: &str,
        instant: DateTime<Utc>,
    ) -> Result<DateTime<FixedOffset>, IcsError> {
        if id.eq_ignore_ascii_case("UTC") && !self.definitions.contains_key(id) {
            return Ok(instant.fixed_offset());
        }
        if let Some(table) = self.table(id, instant.naive_utc())? {
            let mut off = table.changes[0].before;
            for change in &table.changes {
                let change_utc = change
                    .at
                    .checked_sub_offset(change.before)
                    .ok_or_else(|| IcsError::Malformed("VTIMEZONE offset overflow".into()))?;
                if change_utc > instant.naive_utc() {
                    break;
                }
                off = change.after;
            }
            Ok(instant.with_timezone(&off))
        } else {
            let tz = resolve_iana(id)
                .ok_or_else(|| IcsError::Malformed(format!("unknown time zone {id:?}")))?;
            Ok(instant.with_timezone(&tz).fixed_offset())
        }
    }
}

fn format_offset(offset_secs: i32) -> String {
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let abs = offset_secs.unsigned_abs();
    let hours = abs / 3600;
    let minutes = (abs % 3600) / 60;
    format!("{sign}{hours:02}{minutes:02}")
}

/// Emits an RFC 5545 `VTIMEZONE` component for an IANA zone covering transitions around `year`.
pub(super) fn push_vtimezone(lines: &mut Vec<String>, tz: Tz, year: i32) {
    lines.push("BEGIN:VTIMEZONE".to_owned());
    lines.push(format!("TZID:{}", tz.name()));
    let Some(mut prev) = NaiveDate::from_ymd_opt(year, 1, 1)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|dt| dt.and_utc())
    else {
        lines.push("END:VTIMEZONE".to_owned());
        return;
    };
    let mut transitions: Vec<(DateTime<Utc>, i32, i32, String)> = Vec::new();
    let mut prev_offset = prev.with_timezone(&tz).offset().fix().local_minus_utc();
    // Scan 366 days to detect any DST transitions in `year`, then binary-search to the minute.
    for _ in 1..=366 {
        let probe = prev + Duration::days(1);
        let probe_offset = probe.with_timezone(&tz).offset().fix().local_minus_utc();
        if probe_offset != prev_offset {
            let mut lo = prev;
            let mut hi = probe;
            while hi - lo > Duration::minutes(1) {
                let mid = lo + (hi - lo) / 2;
                if mid.with_timezone(&tz).offset().fix().local_minus_utc() == prev_offset {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let after = hi.with_timezone(&tz);
            let name = after.offset().abbreviation().unwrap_or("LMT").to_owned();
            transitions.push((hi, prev_offset, probe_offset, name));
            prev_offset = probe_offset;
        }
        prev = probe;
    }
    if transitions.is_empty() {
        let sample = prev.with_timezone(&tz);
        let off = format_offset(prev_offset);
        let name = sample.offset().abbreviation().unwrap_or("STD");
        lines.push("BEGIN:STANDARD".to_owned());
        lines.push("DTSTART:19700101T000000".to_owned());
        lines.push(format!("TZOFFSETFROM:{off}"));
        lines.push(format!("TZOFFSETTO:{off}"));
        lines.push(format!("TZNAME:{name}"));
        lines.push("END:STANDARD".to_owned());
    } else {
        for (at, before, after, name) in transitions {
            let kind = if after > before {
                "DAYLIGHT"
            } else {
                "STANDARD"
            };
            let local_wall =
                (at.naive_utc() + Duration::seconds(i64::from(before))).format("%Y%m%dT%H%M%S");
            lines.push(format!("BEGIN:{kind}"));
            lines.push(format!("DTSTART:{local_wall}"));
            lines.push(format!("TZOFFSETFROM:{}", format_offset(before)));
            lines.push(format!("TZOFFSETTO:{}", format_offset(after)));
            lines.push(format!("TZNAME:{name}"));
            lines.push(format!("END:{kind}"));
        }
    }
    lines.push("END:VTIMEZONE".to_owned());
}
