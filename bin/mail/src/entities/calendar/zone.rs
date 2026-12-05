//! RFC 5545 §§3.3.5 and 3.6.5. Embedded observances take precedence over system tzdb names.
use super::{Issue, Parsed, value};
use chrono::{DateTime, Duration, FixedOffset, NaiveDateTime, Offset, TimeZone, Utc};
use chrono_tz::{GapInfo, Tz};
use icalendar::parser::Component;
use rrule::{RRule, RRuleSet, Unvalidated};
use std::collections::HashMap;

pub(super) fn datetime(s: &str) -> Parsed<NaiveDateTime> {
    if s.len() != 15 {
        return Err(Issue::Invalid);
    }
    NaiveDateTime::parse_from_str(s, "%Y%m%dT%H%M%S").map_err(|_| Issue::Invalid)
}
fn offset(s: &str) -> Parsed<FixedOffset> {
    let split = |r: std::ops::Range<usize>| {
        s.get(r)
            .and_then(|p| p.parse::<i32>().ok())
            .ok_or(Issue::Invalid)
    };
    if !matches!(s.len(), 5 | 7) || !s.as_bytes()[1..].iter().all(u8::is_ascii_digit) {
        return Err(Issue::Invalid);
    }
    let sign = match s.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return Err(Issue::Invalid),
    };
    let (h, m, sec) = (
        split(1..3)?,
        split(3..5)?,
        if s.len() == 7 { split(5..7)? } else { 0 },
    );
    if h > 23 || m > 59 || sec > 59 {
        return Err(Issue::Invalid);
    }
    FixedOffset::east_opt(sign * (3600 * h + 60 * m + sec)).ok_or(Issue::Invalid)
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
pub(super) struct Zones<'a> {
    definitions: HashMap<&'a str, Vec<&'a Component<'a>>>,
    tables: HashMap<String, Table>,
}
impl<'a> Zones<'a> {
    pub(super) fn new(doc: &'a Component<'a>) -> Self {
        let mut definitions: HashMap<_, Vec<_>> = HashMap::new();
        for c in &doc.components {
            if c.name.as_str().eq_ignore_ascii_case("VTIMEZONE")
                && let Some(name) = value(c, "TZID")
            {
                definitions.entry(name).or_default().push(c);
            }
        }
        Self {
            definitions,
            tables: HashMap::new(),
        }
    }
    fn table(&mut self, id: &str, wall: NaiveDateTime) -> Parsed<Option<&Table>> {
        let Some(defs) = self.definitions.get(id) else {
            return Ok(None);
        };
        let [c] = defs.as_slice() else {
            return Err(Issue::Invalid);
        };
        if self.tables.get(id).is_none_or(|t| wall > t.through) {
            let through = wall
                .checked_add_signed(Duration::days(370))
                .ok_or(Issue::Invalid)?;
            let mut changes = Vec::new();
            for rule in c.components.iter().filter(|c| {
                ["STANDARD", "DAYLIGHT"]
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(c.name.as_str()))
            }) {
                let need = |k| value(rule, k).ok_or(Issue::Invalid);
                let start = datetime(need("DTSTART")?)?;
                let before = offset(need("TZOFFSETFROM")?)?;
                let after = offset(need("TZOFFSETTO")?)?;
                let change = |at| Change { at, before, after };
                changes.push(change(start));
                for p in &rule.properties {
                    match p.name.as_str().to_ascii_uppercase().as_str() {
                        "RDATE" => {
                            for s in p.val.as_str().split(',') {
                                changes.push(change(datetime(s)?));
                            }
                        }
                        "RRULE" => {
                            // Recurrence runs in wall time. UNTIL in a VTIMEZONE rule is UTC; map its bound back using TZOFFSETFROM.
                            let mut fields = Vec::new();
                            for entry in p.val.as_str().to_ascii_uppercase().split(';') {
                                if let Some(bound) = entry.strip_prefix("UNTIL=") {
                                    let bound =
                                        datetime(bound.strip_suffix('Z').ok_or(Issue::Invalid)?)?
                                            .checked_add_offset(before)
                                            .ok_or(Issue::Invalid)?;
                                    fields
                                        .push(format!("UNTIL={}Z", bound.format("%Y%m%dT%H%M%S")));
                                } else {
                                    fields.push(entry.to_owned());
                                }
                            }
                            let start = rrule::Tz::UTC.from_utc_datetime(&start);
                            let r: RRule<Unvalidated> =
                                fields.join(";").parse().map_err(|_| Issue::Invalid)?;
                            let r = r.validate(start).map_err(|_| Issue::Invalid)?;
                            // The recurrence iterator buffers a frequency period before yielding.
                            // Bound its time-of-day expansion as well as the output transitions.
                            let times_per_day = [
                                r.get_by_hour().len(),
                                r.get_by_minute().len(),
                                r.get_by_second().len(),
                            ]
                            .into_iter()
                            .map(|count| count.max(1))
                            .fold(1usize, usize::saturating_mul);
                            if times_per_day > 64 {
                                return Err(Issue::Limit);
                            }
                            let occurrences = RRuleSet::new(start)
                                .rrule(r)
                                .before(rrule::Tz::UTC.from_utc_datetime(&through))
                                .all(2048);
                            if occurrences.limited {
                                return Err(Issue::Limit);
                            }
                            changes.extend(
                                occurrences.dates.into_iter().map(|d| change(d.naive_utc())),
                            );
                        }
                        _ => {}
                    }
                    if changes.len() > 4096 {
                        return Err(Issue::Limit);
                    }
                }
            }
            if changes.is_empty() {
                return Err(Issue::Invalid);
            }
            changes.sort_by_key(|t| t.at);
            self.tables
                .insert(id.to_owned(), Table { changes, through });
        }
        Ok(self.tables.get(id))
    }
    pub(super) fn local(&mut self, id: &str, wall: NaiveDateTime) -> Parsed<DateTime<FixedOffset>> {
        let offset = if let Some(table) = self.table(id, wall)? {
            let mut off = table.changes[0].before;
            for t in &table.changes {
                // Folds choose the first occurrence. Gaps retain the preceding offset.
                let gap = (t.after.local_minus_utc() - t.before.local_minus_utc()).max(0);
                let wall_after =
                    t.at.checked_add_signed(Duration::seconds(gap.into()))
                        .ok_or(Issue::Invalid)?;
                if wall < wall_after {
                    break;
                }
                off = t.after;
            }
            off
        } else {
            let tz = id
                .trim_start_matches('/')
                .parse::<Tz>()
                .map_err(|_| Issue::UnknownZone(id.to_owned()))?;
            if let Some(dt) = tz.from_local_datetime(&wall).earliest() {
                return Ok(dt.fixed_offset());
            }
            GapInfo::new(&wall, &tz)
                .and_then(|g| g.begin)
                .map(|(_, offset)| offset.fix())
                .ok_or(Issue::Invalid)?
        };
        offset
            .from_local_datetime(&wall)
            .single()
            .ok_or(Issue::Invalid)
    }
    pub(super) fn instant(
        &mut self,
        id: &str,
        instant: DateTime<Utc>,
    ) -> Parsed<DateTime<FixedOffset>> {
        if id == "UTC" && !self.definitions.contains_key(id) {
            return Ok(instant.fixed_offset());
        }
        if let Some(table) = self.table(id, instant.naive_utc())? {
            let mut offset = table.changes[0].before;
            for t in &table.changes {
                if t.at.checked_sub_offset(t.before).ok_or(Issue::Invalid)? > instant.naive_utc() {
                    break;
                }
                offset = t.after;
            }
            Ok(instant.with_timezone(&offset))
        } else {
            let tz = id
                .trim_start_matches('/')
                .parse::<Tz>()
                .map_err(|_| Issue::UnknownZone(id.to_owned()))?;
            Ok(instant.with_timezone(&tz).fixed_offset())
        }
    }
}
