//! RFC 5545 / RFC 5546 / RFC 7986 serializer with UTF-8-safe 75-octet content-line folding.
use super::super::model::{
    AlarmAnchor, AlarmTrigger, CalendarEvent, EventStatus, EventTiming, OccurrenceKey, Participant,
    ParticipantRole,
};
use super::zones::{push_vtimezone, resolve_iana};
use super::{IcsDocument, PRODID};
use chrono::{DateTime, Datelike, Duration, FixedOffset, Utc};
use chrono_tz::Tz;
use std::collections::BTreeMap;

/// RFC 5545 §3.1: content lines SHOULD NOT exceed 75 octets excluding the trailing CRLF.
const MAX_LINE_OCTETS: usize = 75;

pub(super) fn document(doc: &IcsDocument) -> String {
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_owned(),
        "VERSION:2.0".to_owned(),
        format!("PRODID:{PRODID}"),
        "CALSCALE:GREGORIAN".to_owned(),
    ];
    if let Some(method) = doc.method {
        lines.push(format!("METHOD:{}", method.as_ical()));
    }
    if let Some(name) = &doc.name {
        let escaped = escape_text(name);
        lines.push(format!("NAME:{escaped}"));
        lines.push(format!("X-WR-CALNAME:{escaped}"));
    }
    if let Some(color) = doc.color {
        lines.push(format!("COLOR:{color}"));
    }

    // Emit one VTIMEZONE per referenced non-UTC IANA zone, sorted for deterministic diffs.
    let mut zones: BTreeMap<&'static str, (Tz, i32)> = BTreeMap::new();
    for event in &doc.events {
        if let EventTiming::Zoned { start, tzid, .. } = &event.timing
            && let Some(tz) = resolve_iana(tzid)
            && tz != chrono_tz::UTC
        {
            zones.entry(tz.name()).or_insert((tz, start.year()));
        }
    }
    for (tz, year) in zones.values() {
        push_vtimezone(&mut lines, *tz, *year);
    }

    for event in &doc.events {
        push_event(&mut lines, event);
    }
    lines.push("END:VCALENDAR".to_owned());

    let mut out = String::new();
    for line in &lines {
        fold_line(&mut out, line);
    }
    out
}

fn push_event(lines: &mut Vec<String>, event: &CalendarEvent) {
    lines.push("BEGIN:VEVENT".to_owned());
    lines.push(format!("UID:{}", sanitize_inline(event.uid.as_str())));
    let stamp = event.last_modified.unwrap_or_else(Utc::now);
    lines.push(format!("DTSTAMP:{}", format_utc(stamp)));
    lines.push(format!("SEQUENCE:{}", event.sequence));

    match &event.timing {
        EventTiming::AllDay {
            start,
            end_exclusive,
        } => {
            lines.push(format!("DTSTART;VALUE=DATE:{}", start.format("%Y%m%d")));
            lines.push(format!(
                "DTEND;VALUE=DATE:{}",
                end_exclusive.format("%Y%m%d")
            ));
        }
        EventTiming::Floating { start, end } => {
            lines.push(format!("DTSTART:{}", start.format("%Y%m%dT%H%M%S")));
            lines.push(format!("DTEND:{}", end.format("%Y%m%dT%H%M%S")));
        }
        EventTiming::Zoned { start, end, tzid } => {
            lines.push(format_zoned_prop("DTSTART", *start, tzid));
            lines.push(format_zoned_prop("DTEND", *end, tzid));
        }
    }

    if let Some(key) = event.recurrence_id {
        lines.push(format_occurrence_key(
            "RECURRENCE-ID",
            key,
            event.timing.zone(),
        ));
    }

    if let Some(spec) = &event.recurrence {
        if let Some(rule) = &spec.rule {
            lines.push(format!("RRULE:{rule}"));
        }
        for key in &spec.rdates {
            lines.push(format_occurrence_key("RDATE", *key, event.timing.zone()));
        }
        for key in &spec.exdates {
            lines.push(format_occurrence_key("EXDATE", *key, event.timing.zone()));
        }
    }

    lines.push(format!("SUMMARY:{}", escape_text(&event.summary)));
    if !event.description.is_empty() {
        lines.push(format!("DESCRIPTION:{}", escape_text(&event.description)));
    }
    if !event.location.is_empty() {
        lines.push(format!("LOCATION:{}", escape_text(&event.location)));
    }
    if let Some(url) = &event.conference_url {
        let clean = sanitize_inline(url);
        lines.push(format!("CONFERENCE;VALUE=URI;FEATURE=VIDEO:{clean}"));
        lines.push(format!("URL:{clean}"));
    }
    if !event.categories.is_empty() {
        let joined = event
            .categories
            .iter()
            .map(|c| escape_text(c))
            .collect::<Vec<_>>()
            .join(",");
        lines.push(format!("CATEGORIES:{joined}"));
    }
    lines.push(format!(
        "STATUS:{}",
        match event.status {
            EventStatus::Confirmed => "CONFIRMED",
            EventStatus::Tentative => "TENTATIVE",
            EventStatus::Cancelled => "CANCELLED",
        }
    ));
    if let Some(color) = event.color {
        lines.push(format!("COLOR:{color}"));
    }
    if let Some(org) = &event.organizer {
        lines.push(format_organizer(org));
    }
    for attendee in &event.attendees {
        lines.push(format_attendee(attendee));
    }
    if let Some(modified) = event.last_modified {
        lines.push(format!("LAST-MODIFIED:{}", format_utc(modified)));
    }
    for alarm in &event.alarms {
        push_alarm(lines, *alarm, &event.summary);
    }
    lines.push("END:VEVENT".to_owned());
}

fn format_utc(dt: DateTime<Utc>) -> String {
    dt.format("%Y%m%dT%H%M%SZ").to_string()
}

fn format_zoned_prop(name: &str, dt: DateTime<FixedOffset>, tzid: &str) -> String {
    if tzid.eq_ignore_ascii_case("UTC") {
        format!("{name}:{}", format_utc(dt.with_timezone(&Utc)))
    } else if let Some(tz) = resolve_iana(tzid) {
        let local = dt.with_timezone(&tz);
        format!(
            "{name};TZID={}:{}",
            tz.name(),
            local.format("%Y%m%dT%H%M%S")
        )
    } else {
        format!(
            "{name};TZID={}:{}",
            quote_param(tzid),
            dt.format("%Y%m%dT%H%M%S")
        )
    }
}

fn format_occurrence_key(name: &str, key: OccurrenceKey, zone: Option<Tz>) -> String {
    match key {
        OccurrenceKey::Date(d) => format!("{name};VALUE=DATE:{}", d.format("%Y%m%d")),
        OccurrenceKey::Floating(dt) => format!("{name}:{}", dt.format("%Y%m%dT%H%M%S")),
        OccurrenceKey::Instant(utc) => match zone {
            Some(tz) if tz != chrono_tz::UTC => {
                let local = utc.with_timezone(&tz);
                format!(
                    "{name};TZID={}:{}",
                    tz.name(),
                    local.format("%Y%m%dT%H%M%S")
                )
            }
            _ => format!("{name}:{}", format_utc(utc)),
        },
    }
}

fn format_organizer(p: &Participant) -> String {
    let mut line = String::from("ORGANIZER");
    if let Some(cn) = &p.common_name {
        line.push_str(";CN=");
        line.push_str(&quote_param(cn));
    }
    line.push_str(":mailto:");
    line.push_str(&sanitize_inline(&p.address));
    line
}

fn format_attendee(p: &Participant) -> String {
    let mut line = String::from("ATTENDEE");
    let role = match p.role {
        ParticipantRole::Chair => "CHAIR",
        ParticipantRole::Required => "REQ-PARTICIPANT",
        ParticipantRole::Optional => "OPT-PARTICIPANT",
        ParticipantRole::NonParticipant => "NON-PARTICIPANT",
    };
    line.push_str(";ROLE=");
    line.push_str(role);
    line.push_str(";PARTSTAT=");
    line.push_str(p.partstat.as_ical());
    if p.rsvp {
        line.push_str(";RSVP=TRUE");
    }
    if let Some(cn) = &p.common_name {
        line.push_str(";CN=");
        line.push_str(&quote_param(cn));
    }
    line.push_str(":mailto:");
    line.push_str(&sanitize_inline(&p.address));
    line
}

fn push_alarm(lines: &mut Vec<String>, trigger: AlarmTrigger, summary: &str) {
    lines.push("BEGIN:VALARM".to_owned());
    lines.push("ACTION:DISPLAY".to_owned());
    lines.push(format!(
        "DESCRIPTION:{}",
        escape_text(if summary.is_empty() {
            "Reminder"
        } else {
            summary
        })
    ));
    match trigger {
        AlarmTrigger::Relative { offset, anchor } => {
            let related = match anchor {
                AlarmAnchor::Start => "",
                AlarmAnchor::End => ";RELATED=END",
            };
            lines.push(format!("TRIGGER{related}:{}", format_duration(offset)));
        }
        AlarmTrigger::Absolute(at) => {
            lines.push(format!("TRIGGER;VALUE=DATE-TIME:{}", format_utc(at)));
        }
    }
    lines.push("END:VALARM".to_owned());
}

pub(super) fn format_duration(duration: Duration) -> String {
    let negative = duration < Duration::zero();
    let total = duration.num_seconds().unsigned_abs();
    let prefix = if negative { "-P" } else { "P" };
    if total == 0 {
        return "PT0S".to_owned();
    }
    if total.is_multiple_of(7 * 86_400) {
        return format!("{prefix}{}W", total / (7 * 86_400));
    }
    let days = total / 86_400;
    let rem = total % 86_400;
    let hours = rem / 3_600;
    let minutes = (rem % 3_600) / 60;
    let seconds = rem % 60;
    let mut out = String::from(prefix);
    if days > 0 {
        out.push_str(&format!("{days}D"));
    }
    if rem > 0 {
        out.push('T');
        if hours > 0 {
            out.push_str(&format!("{hours}H"));
        }
        if minutes > 0 {
            out.push_str(&format!("{minutes}M"));
        }
        if seconds > 0 {
            out.push_str(&format!("{seconds}S"));
        }
    }
    out
}

pub(crate) fn escape_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn sanitize_inline(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).collect()
}

fn quote_param(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| !c.is_control() && *c != '"')
        .collect();
    if clean.contains([':', ';', ',', ' ']) {
        format!("\"{clean}\"")
    } else {
        clean
    }
}

/// Folds one logical content line into CRLF-terminated physical lines of at most 75 UTF-8 octets.
pub(crate) fn fold_line(out: &mut String, line: &str) {
    let mut current_octets = 0usize;
    let limit = MAX_LINE_OCTETS;
    for ch in line.chars() {
        let len = ch.len_utf8();
        if current_octets + len > limit && current_octets > 0 {
            out.push_str("\r\n ");
            // Continuation line starts with 1 space octet, leaving 74 octets for payload.
            current_octets = 1;
        }
        out.push(ch);
        current_octets += len;
    }
    out.push_str("\r\n");
}
