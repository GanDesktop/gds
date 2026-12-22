//! RFC 5545 / RFC 5546 / RFC 7986 parser from raw bytes into [`IcsDocument`].
use super::super::model::{
    AlarmAnchor, AlarmTrigger, CalendarEvent, CalendarId, EventStatus, EventTiming, EventUid,
    ItipMethod, OccurrenceKey, PartStat, Participant, ParticipantRole, RecurrenceRule,
    RecurrenceSpec, Rgb,
};
use super::zones::{Zones, parse_datetime};
use super::{IcsDocument, IcsError};
use chrono::{DateTime, Days, Duration, FixedOffset, NaiveDate, NaiveDateTime, Utc};
use icalendar::parser::{Component, Property};
use std::str::FromStr;

const MAX_ICS_BYTES: usize = 4 * 1024 * 1024;
const MAX_NESTING_DEPTH: usize = 12;
const MAX_COMPONENTS: usize = 4096;

pub(super) fn parse(
    bytes: &[u8],
    charset: Option<&str>,
    calendar_id: &CalendarId,
) -> Result<IcsDocument, IcsError> {
    let decoded = unfold_and_decode(bytes, charset)?;
    let (decoded, was_v1) = super::vcs::normalize_vcalendar_1_0(&decoded);
    validate_structure(&decoded)?;
    let components = icalendar::parser::read_calendar_simple(&decoded)
        .map_err(|e| IcsError::Malformed(format!("{e:?}")))?;
    if components.is_empty() {
        return Err(IcsError::NotCalendar);
    }

    let mut result = IcsDocument::default();
    if was_v1 {
        result
            .warnings
            .push("normalized vCalendar 1.0 (.vcs) to RFC 5545".to_owned());
    }
    let mut found_calendar = false;
    for doc in components {
        if !doc.name.as_str().eq_ignore_ascii_case("VCALENDAR") {
            result
                .warnings
                .push(format!("ignored top-level component {}", doc.name.as_str()));
            continue;
        }
        found_calendar = true;
        if result.method.is_none()
            && let Some(raw) = prop_value(&doc, "METHOD")
        {
            result.method = ItipMethod::from_str(raw).ok();
        }
        if result.name.is_none() {
            result.name = prop_value(&doc, "NAME")
                .or_else(|| prop_value(&doc, "X-WR-CALNAME"))
                .map(unescape_text);
        }
        if result.color.is_none() {
            result.color = prop_value(&doc, "COLOR")
                .or_else(|| prop_value(&doc, "X-APPLE-CALENDAR-COLOR"))
                .and_then(parse_color);
        }

        let mut zones = Zones::new(&doc);
        for component in &doc.components {
            if !component.name.as_str().eq_ignore_ascii_case("VEVENT") {
                continue;
            }
            match parse_event(component, calendar_id, result.method, &mut zones) {
                Ok(event) => result.events.push(event),
                Err(reason) => result.warnings.push(reason),
            }
        }
    }
    if !found_calendar {
        return Err(IcsError::NotCalendar);
    }
    Ok(result)
}

/// Unfolds CRLF/LF + WSP at the raw byte level BEFORE charset decoding so multi-byte UTF-8
/// characters split across a fold are reassembled intact (RFC 5545 §3.1).
pub(crate) fn unfold_and_decode(bytes: &[u8], charset: Option<&str>) -> Result<String, IcsError> {
    if bytes.len() > MAX_ICS_BYTES {
        return Err(IcsError::TooLarge {
            limit: MAX_ICS_BYTES,
        });
    }
    let mut unfolded = Vec::with_capacity(bytes.len());
    for line in bytes.split_inclusive(|&b| b == b'\n') {
        if matches!(line.first(), Some(b' ' | b'\t')) && unfolded.ends_with(b"\n") {
            unfolded.pop();
            if unfolded.ends_with(b"\r") {
                unfolded.pop();
            }
            unfolded.extend_from_slice(&line[1..]);
        } else {
            unfolded.extend_from_slice(line);
        }
    }
    let encoding = match charset {
        Some(label) => encoding_rs::Encoding::for_label(label.as_bytes())
            .ok_or_else(|| IcsError::Charset(label.to_owned()))?,
        None => encoding_rs::UTF_8,
    };
    let decoded = encoding
        .decode_without_bom_handling_and_without_replacement(&unfolded)
        .ok_or_else(|| IcsError::Charset(charset.unwrap_or("utf-8").to_owned()))?;
    Ok(decoded.trim_start_matches('\u{feff}').to_owned())
}

pub(crate) fn validate_structure(source: &str) -> Result<(), IcsError> {
    let mut stack: Vec<&str> = Vec::new();
    let mut count = 0usize;
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            return Err(IcsError::Malformed(format!(
                "missing ':' in content line {trimmed:?}"
            )));
        };
        if key.eq_ignore_ascii_case("BEGIN") {
            if stack.len() >= MAX_NESTING_DEPTH {
                return Err(IcsError::TooDeep {
                    limit: MAX_NESTING_DEPTH,
                });
            }
            if count >= MAX_COMPONENTS {
                return Err(IcsError::TooManyComponents {
                    limit: MAX_COMPONENTS,
                });
            }
            count += 1;
            stack.push(value.trim());
        } else if key.eq_ignore_ascii_case("END") {
            let expected = value.trim();
            if stack
                .pop()
                .is_none_or(|open| !open.eq_ignore_ascii_case(expected))
            {
                return Err(IcsError::Malformed(format!("mismatched END:{expected}")));
            }
        } else if stack.is_empty() {
            return Err(IcsError::Malformed(format!(
                "property outside component: {key}"
            )));
        }
    }
    if let Some(unclosed) = stack.last() {
        return Err(IcsError::Malformed(format!("unclosed BEGIN:{unclosed}")));
    }
    Ok(())
}

pub(crate) fn prop<'a>(c: &'a Component<'_>, name: &str) -> Option<&'a Property<'a>> {
    c.properties
        .iter()
        .find(|p| p.name.as_str().eq_ignore_ascii_case(name))
}

pub(crate) fn prop_value<'a>(c: &'a Component<'_>, name: &str) -> Option<&'a str> {
    prop(c, name).map(|p| p.val.as_str())
}

pub(crate) fn param<'a>(p: &'a Property<'_>, name: &str) -> Option<&'a str> {
    p.params
        .iter()
        .find(|param| param.key.as_str().eq_ignore_ascii_case(name))
        .and_then(|param| param.val.as_ref())
        .map(|val| val.as_str().trim_matches('"'))
}

#[derive(Clone, Debug)]
enum ParsedPoint {
    Date(NaiveDate),
    Floating(NaiveDateTime),
    Zoned {
        time: DateTime<FixedOffset>,
        tzid: String,
    },
}

impl ParsedPoint {
    fn key(&self) -> OccurrenceKey {
        match self {
            Self::Date(d) => OccurrenceKey::Date(*d),
            Self::Floating(dt) => OccurrenceKey::Floating(*dt),
            Self::Zoned { time, .. } => OccurrenceKey::Instant(time.with_timezone(&Utc)),
        }
    }
}

fn parse_point(
    raw: &str,
    value_param: Option<&str>,
    tzid_param: Option<&str>,
    zones: &mut Zones<'_>,
) -> Result<ParsedPoint, IcsError> {
    let raw = raw.trim();
    if value_param.is_some_and(|v| v.eq_ignore_ascii_case("DATE"))
        || (value_param.is_none() && tzid_param.is_none() && raw.len() == 8)
    {
        if tzid_param.is_some() || raw.len() != 8 {
            return Err(IcsError::Malformed(format!("invalid DATE value {raw:?}")));
        }
        let date = NaiveDate::parse_from_str(raw, "%Y%m%d")
            .map_err(|_| IcsError::Malformed(format!("invalid DATE {raw:?}")))?;
        return Ok(ParsedPoint::Date(date));
    }
    if value_param.is_some_and(|v| !v.eq_ignore_ascii_case("DATE-TIME")) {
        return Err(IcsError::Malformed(format!(
            "unsupported VALUE={value_param:?}"
        )));
    }
    if let Some(utc) = raw.strip_suffix('Z') {
        if tzid_param.is_some() {
            return Err(IcsError::Malformed("UTC value must not carry TZID".into()));
        }
        let dt = parse_datetime(utc)?.and_utc().fixed_offset();
        return Ok(ParsedPoint::Zoned {
            time: dt,
            tzid: "UTC".to_owned(),
        });
    }
    let wall = parse_datetime(raw)?;
    match tzid_param {
        Some(tzid) => {
            let time = zones.local(tzid, wall)?;
            Ok(ParsedPoint::Zoned {
                time,
                tzid: tzid.to_owned(),
            })
        }
        None => Ok(ParsedPoint::Floating(wall)),
    }
}

fn parse_property_point(p: &Property<'_>, zones: &mut Zones<'_>) -> Result<ParsedPoint, IcsError> {
    parse_point(p.val.as_str(), param(p, "VALUE"), param(p, "TZID"), zones)
}

/// Parses an RFC 5545 §3.3.6 `DURATION` value (`[+-]P(nW | [nD][T[nH][nM][nS]])`).
pub(crate) fn parse_duration(raw: &str) -> Result<(Duration, bool), IcsError> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 64 {
        return Err(IcsError::Malformed(format!("invalid DURATION {raw:?}")));
    }
    let (sign, rest) = if let Some(r) = s.strip_prefix('-') {
        (-1i64, r)
    } else if let Some(r) = s.strip_prefix('+') {
        (1i64, r)
    } else {
        (1i64, s)
    };
    let Some(mut rest) = rest.strip_prefix('P') else {
        return Err(IcsError::Malformed(format!("DURATION missing P: {raw:?}")));
    };
    if rest.is_empty() {
        return Err(IcsError::Malformed(format!("empty DURATION {raw:?}")));
    }
    let mut in_time = false;
    let mut has_time = false;
    let mut has_part = false;
    let mut total_secs = 0i64;
    while !rest.is_empty() {
        if let Some(after_t) = rest.strip_prefix('T') {
            if in_time || after_t.is_empty() {
                return Err(IcsError::Malformed(format!("invalid DURATION {raw:?}")));
            }
            in_time = true;
            has_time = true;
            rest = after_t;
            continue;
        }
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || digits >= rest.len() {
            return Err(IcsError::Malformed(format!("invalid DURATION {raw:?}")));
        }
        let value: i64 = rest[..digits]
            .parse()
            .map_err(|_| IcsError::Malformed(format!("DURATION overflow {raw:?}")))?;
        let unit = rest.as_bytes()[digits];
        rest = &rest[digits + 1..];
        let mult = match (in_time, unit) {
            (false, b'W') if !has_part && rest.is_empty() => 7 * 86_400,
            (false, b'D') => 86_400,
            (true, b'H') => 3_600,
            (true, b'M') => 60,
            (true, b'S') => 1,
            _ => {
                return Err(IcsError::Malformed(format!(
                    "unexpected unit in DURATION {raw:?}"
                )));
            }
        };
        has_part = true;
        total_secs = value
            .checked_mul(mult)
            .and_then(|delta| total_secs.checked_add(delta))
            .ok_or_else(|| IcsError::Malformed(format!("DURATION overflow {raw:?}")))?;
    }
    if !has_part {
        return Err(IcsError::Malformed(format!("empty DURATION {raw:?}")));
    }
    let signed = total_secs
        .checked_mul(sign)
        .ok_or_else(|| IcsError::Malformed(format!("DURATION overflow {raw:?}")))?;
    Ok((Duration::seconds(signed), has_time))
}

fn add_duration(
    start: &ParsedPoint,
    duration_str: &str,
    zones: &mut Zones<'_>,
) -> Result<ParsedPoint, IcsError> {
    let (dur, has_time) = parse_duration(duration_str)?;
    if dur < Duration::zero() {
        return Err(IcsError::Malformed(
            "VEVENT DURATION must not be negative".into(),
        ));
    }
    let whole_days = dur.num_days();
    let rem_secs = dur - Duration::days(whole_days);
    let days = Days::new(u64::try_from(whole_days).unwrap_or(0));
    match start {
        ParsedPoint::Date(d) => {
            if has_time {
                return Err(IcsError::Malformed(
                    "DATE DTSTART cannot add time DURATION".into(),
                ));
            }
            let end = d
                .checked_add_days(days)
                .ok_or_else(|| IcsError::Malformed("date overflow".into()))?;
            Ok(ParsedPoint::Date(end))
        }
        ParsedPoint::Floating(w) => {
            let end = w
                .checked_add_days(days)
                .and_then(|dt| dt.checked_add_signed(rem_secs))
                .ok_or_else(|| IcsError::Malformed("date-time overflow".into()))?;
            Ok(ParsedPoint::Floating(end))
        }
        ParsedPoint::Zoned { time, tzid } => {
            // RFC 5545 §3.3.6: nominal days advance wall-clock; hours/minutes/seconds advance UTC.
            let base = if whole_days == 0 {
                *time
            } else {
                let wall = time
                    .naive_local()
                    .checked_add_days(days)
                    .ok_or_else(|| IcsError::Malformed("date-time overflow".into()))?;
                zones.local(tzid, wall)?
            };
            let end_utc = base
                .with_timezone(&Utc)
                .checked_add_signed(rem_secs)
                .ok_or_else(|| IcsError::Malformed("date-time overflow".into()))?;
            Ok(ParsedPoint::Zoned {
                time: zones.instant(tzid, end_utc)?,
                tzid: tzid.clone(),
            })
        }
    }
}

fn parse_timing(c: &Component<'_>, zones: &mut Zones<'_>) -> Result<EventTiming, IcsError> {
    let start_prop =
        prop(c, "DTSTART").ok_or_else(|| IcsError::Malformed("VEVENT missing DTSTART".into()))?;
    let start = parse_property_point(start_prop, zones)?;
    let end = match (prop(c, "DTEND"), prop_value(c, "DURATION")) {
        (Some(_), Some(_)) => {
            return Err(IcsError::Malformed(
                "VEVENT cannot have both DTEND and DURATION".into(),
            ));
        }
        (Some(p), None) => Some(parse_property_point(p, zones)?),
        (None, Some(dur)) => Some(add_duration(&start, dur, zones)?),
        (None, None) => None,
    };
    match (start, end) {
        (ParsedPoint::Date(s), Some(ParsedPoint::Date(e))) => {
            if e < s {
                return Err(IcsError::Malformed("DTEND precedes DTSTART".into()));
            }
            let end_exclusive = if e == s { s.succ_opt().unwrap_or(s) } else { e };
            Ok(EventTiming::AllDay {
                start: s,
                end_exclusive,
            })
        }
        (ParsedPoint::Date(s), None) => {
            let end_exclusive = s
                .succ_opt()
                .ok_or_else(|| IcsError::Malformed("date overflow".into()))?;
            Ok(EventTiming::AllDay {
                start: s,
                end_exclusive,
            })
        }
        (ParsedPoint::Floating(s), Some(ParsedPoint::Floating(e))) => {
            if e < s {
                return Err(IcsError::Malformed("DTEND precedes DTSTART".into()));
            }
            Ok(EventTiming::Floating { start: s, end: e })
        }
        (ParsedPoint::Floating(s), None) => Ok(EventTiming::Floating { start: s, end: s }),
        (ParsedPoint::Zoned { time: s, tzid }, Some(ParsedPoint::Zoned { time: e, .. })) => {
            if e < s {
                return Err(IcsError::Malformed("DTEND precedes DTSTART".into()));
            }
            Ok(EventTiming::Zoned {
                start: s,
                end: e,
                tzid,
            })
        }
        (ParsedPoint::Zoned { time: s, tzid }, None) => Ok(EventTiming::Zoned {
            start: s,
            end: s,
            tzid,
        }),
        _ => Err(IcsError::Malformed(
            "DTSTART and DTEND have incompatible value types".into(),
        )),
    }
}

fn parse_event(
    c: &Component<'_>,
    calendar_id: &CalendarId,
    method: Option<ItipMethod>,
    zones: &mut Zones<'_>,
) -> Result<CalendarEvent, String> {
    let raw_uid = prop_value(c, "UID").ok_or_else(|| "skipped VEVENT without UID".to_owned())?;
    let uid = EventUid::from_str(raw_uid)
        .map_err(|_| format!("skipped VEVENT with invalid UID {raw_uid:?}"))?;
    let timing = parse_timing(c, zones).map_err(|e| format!("skipped VEVENT {uid}: {e}"))?;

    let summary = prop_value(c, "SUMMARY")
        .map(unescape_text)
        .unwrap_or_default();
    let description = prop_value(c, "DESCRIPTION")
        .map(unescape_text)
        .unwrap_or_default();
    let location = prop_value(c, "LOCATION")
        .map(unescape_text)
        .unwrap_or_default();
    let conference_url = extract_conference_url(c);

    let mut categories = Vec::new();
    for p in c
        .properties
        .iter()
        .filter(|p| p.name.as_str().eq_ignore_ascii_case("CATEGORIES"))
    {
        for cat in split_unescaped_commas(p.val.as_str()) {
            let trimmed = cat.trim();
            if !trimmed.is_empty() && !categories.iter().any(|existing| existing == trimmed) {
                categories.push(trimmed.to_owned());
            }
        }
    }

    let status = match prop_value(c, "STATUS")
        .map(str::to_ascii_uppercase)
        .as_deref()
    {
        Some("TENTATIVE") => EventStatus::Tentative,
        Some("CANCELLED") => EventStatus::Cancelled,
        _ => EventStatus::Confirmed,
    };

    let recurrence_id = match prop(c, "RECURRENCE-ID") {
        Some(p) => Some(
            parse_property_point(p, zones)
                .map_err(|e| format!("skipped VEVENT {uid} with invalid RECURRENCE-ID: {e}"))?
                .key(),
        ),
        None => None,
    };

    let recurrence = parse_recurrence(c, zones)
        .map_err(|e| format!("skipped VEVENT {uid} with invalid recurrence: {e}"))?;

    let organizer = prop(c, "ORGANIZER").and_then(parse_participant);
    let attendees = c
        .properties
        .iter()
        .filter(|p| p.name.as_str().eq_ignore_ascii_case("ATTENDEE"))
        .filter_map(parse_participant)
        .collect();

    let alarms = c
        .components
        .iter()
        .filter(|sub| sub.name.as_str().eq_ignore_ascii_case("VALARM"))
        .filter_map(parse_alarm)
        .collect();

    let sequence = prop_value(c, "SEQUENCE")
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let color = prop_value(c, "COLOR").and_then(parse_color);
    let last_modified = prop_value(c, "LAST-MODIFIED")
        .or_else(|| prop_value(c, "DTSTAMP"))
        .and_then(parse_utc_stamp);

    Ok(CalendarEvent {
        uid,
        calendar_id: calendar_id.clone(),
        summary,
        description,
        location,
        conference_url,
        categories,
        status,
        timing,
        recurrence,
        recurrence_id,
        organizer,
        attendees,
        itip_method: method,
        alarms,
        sequence,
        color,
        last_modified,
        raw_ics: Some(render_raw_component(c)),
    })
}

fn render_raw_component(c: &Component<'_>) -> String {
    let mut out = format!("BEGIN:{}\r\n", c.name.as_str());
    for p in &c.properties {
        out.push_str(&p.to_string());
    }
    for sub in &c.components {
        out.push_str(&render_raw_component(sub));
    }
    out.push_str(&format!("END:{}\r\n", c.name.as_str()));
    out
}

fn parse_recurrence(
    c: &Component<'_>,
    zones: &mut Zones<'_>,
) -> Result<Option<RecurrenceSpec>, IcsError> {
    let rule = match prop_value(c, "RRULE") {
        Some(raw) => Some(
            RecurrenceRule::from_str(raw)
                .map_err(|e| IcsError::Malformed(format!("invalid RRULE: {e}")))?,
        ),
        None => None,
    };
    let mut rdates = Vec::new();
    let mut exdates = Vec::new();
    for p in &c.properties {
        let is_rdate = p.name.as_str().eq_ignore_ascii_case("RDATE");
        let is_exdate = p.name.as_str().eq_ignore_ascii_case("EXDATE");
        if !is_rdate && !is_exdate {
            continue;
        }
        let val_type = param(p, "VALUE");
        let tzid = param(p, "TZID");
        for item in p.val.as_str().split(',') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            // RDATE may specify PERIOD (`start/end`); take the start component as the occurrence key.
            let start_part = item.split_once('/').map_or(item, |(head, _)| head);
            let effective_type = val_type.filter(|v| !v.eq_ignore_ascii_case("PERIOD"));
            let key = parse_point(start_part, effective_type, tzid, zones)?.key();
            if is_rdate {
                rdates.push(key);
            } else {
                exdates.push(key);
            }
        }
    }
    if rule.is_none() && rdates.is_empty() && exdates.is_empty() {
        return Ok(None);
    }
    Ok(Some(RecurrenceSpec {
        rule,
        rdates,
        exdates,
    }))
}

fn parse_participant(p: &Property<'_>) -> Option<Participant> {
    let raw = p.val.as_str().trim();
    if raw.is_empty() {
        return None;
    }
    let address = raw
        .get(..7)
        .filter(|prefix| prefix.eq_ignore_ascii_case("mailto:"))
        .map_or(raw, |_| &raw[7..])
        .trim()
        .to_owned();
    if address.is_empty() {
        return None;
    }
    let common_name = param(p, "CN")
        .map(unescape_text)
        .filter(|name| !name.is_empty());
    let role = match param(p, "ROLE").map(str::to_ascii_uppercase).as_deref() {
        Some("CHAIR") => ParticipantRole::Chair,
        Some("OPT-PARTICIPANT") => ParticipantRole::Optional,
        Some("NON-PARTICIPANT") => ParticipantRole::NonParticipant,
        _ => ParticipantRole::Required,
    };
    let partstat = match param(p, "PARTSTAT").map(str::to_ascii_uppercase).as_deref() {
        Some("ACCEPTED") => PartStat::Accepted,
        Some("TENTATIVE") => PartStat::Tentative,
        Some("DECLINED") => PartStat::Declined,
        _ => PartStat::NeedsAction,
    };
    let rsvp = param(p, "RSVP").is_some_and(|v| v.eq_ignore_ascii_case("TRUE"));
    Some(Participant {
        address,
        common_name,
        role,
        partstat,
        rsvp,
    })
}

fn parse_alarm(c: &Component<'_>) -> Option<AlarmTrigger> {
    let trigger = prop(c, "TRIGGER")?;
    let val = trigger.val.as_str().trim();
    if param(trigger, "VALUE").is_some_and(|v| v.eq_ignore_ascii_case("DATE-TIME")) {
        return parse_utc_stamp(val).map(AlarmTrigger::Absolute);
    }
    let (offset, _) = parse_duration(val).ok()?;
    let anchor = if param(trigger, "RELATED").is_some_and(|r| r.eq_ignore_ascii_case("END")) {
        AlarmAnchor::End
    } else {
        AlarmAnchor::Start
    };
    Some(AlarmTrigger::Relative { offset, anchor })
}

pub(crate) fn parse_utc_stamp(raw: &str) -> Option<DateTime<Utc>> {
    let utc = raw.trim().strip_suffix('Z')?;
    parse_datetime(utc).ok().map(|dt| dt.and_utc())
}

fn extract_conference_url(c: &Component<'_>) -> Option<String> {
    let http = |s: &str| {
        let trimmed = s.trim();
        (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
            .then(|| trimmed.to_owned())
    };
    for name in ["CONFERENCE", "X-GOOGLE-CONFERENCE", "URL"] {
        if let Some(url) = prop_value(c, name).and_then(http) {
            return Some(url);
        }
    }
    None
}

/// RFC 7986 §5.9 `COLOR`: `#RRGGBB` or common CSS3 named colors.
pub(crate) fn parse_color(raw: &str) -> Option<Rgb> {
    let trimmed = raw.trim();
    if let Ok(rgb) = Rgb::from_str(trimmed) {
        return Some(rgb);
    }
    let hex = match trimmed.to_ascii_lowercase().as_str() {
        "blue" | "royalblue" | "dodgerblue" => "#3B82F6",
        "teal" | "turquoise" | "darkturquoise" => "#14B8A6",
        "green" | "seagreen" | "forestgreen" => "#22C55E",
        "gold" | "goldenrod" | "amber" | "yellow" => "#F59E0B",
        "orange" | "darkorange" | "coral" => "#F97316",
        "red" | "crimson" | "firebrick" => "#EF4444",
        "pink" | "deeppink" | "hotpink" => "#EC4899",
        "purple" | "blueviolet" | "rebeccapurple" | "indigo" => "#8B5CF6",
        "gray" | "grey" | "slategray" | "slategrey" => "#64748B",
        _ => return None,
    };
    Rgb::from_str(hex).ok()
}

/// RFC 5545 §3.3.11 TEXT unescaping.
pub(crate) fn unescape_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(',') => out.push(','),
                Some(';') => out.push(';'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub(crate) fn split_unescaped_commas(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(',') => current.push(','),
                Some(';') => current.push(';'),
                Some('\\') => current.push('\\'),
                Some('n' | 'N') => current.push('\n'),
                Some(other) => {
                    current.push('\\');
                    current.push(other);
                }
                None => current.push('\\'),
            }
        } else if c == ',' {
            out.push(std::mem::take(&mut current));
        } else {
            current.push(c);
        }
    }
    out.push(current);
    out
}
