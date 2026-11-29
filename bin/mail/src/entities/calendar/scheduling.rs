//! Scheduling metadata is optional; an unsupported method or version still has a readable preview.
use super::{When, dates, param, prop, value, zone};
use crate::entities::identity::canonical;
use chrono::Utc;
use icalendar::parser::{Component, Property};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Method {
    Request,
    Cancel,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Meeting {
    pub method: Method,
    pub uid: String,
    pub recurrence: String,
    #[serde(default)]
    pub recurrence_line: String,
    #[serde(default)]
    pub recurrence_zone: String,
    pub sequence: u32,
    pub stamp: i64,
    pub organizer: String,
    pub attendees: Vec<String>,
    pub summary: String,
    pub location: String,
    pub start: String,
    pub end: String,
    pub timezone: String,
}
impl Meeting {
    pub(crate) fn matches_mime(&self, declared: Option<&str>) -> bool {
        declared.is_some_and(|s| {
            s.eq_ignore_ascii_case(match self.method {
                Method::Request => "REQUEST",
                Method::Cancel => "CANCEL",
            })
        })
    }
}
pub(crate) fn calendar_address(p: &Property<'_>) -> Option<String> {
    let raw = p.val.as_str();
    if !raw.get(..7)?.eq_ignore_ascii_case("mailto:") {
        return None;
    }
    let addr = percent_encoding::percent_decode_str(&raw[7..])
        .decode_utf8()
        .ok()?;
    if addr.contains(['?', '#', '<', '>', ' ', '\t', ';', '"', ',']) {
        return None;
    }
    canonical(&addr).filter(|v| v.eq_ignore_ascii_case(&addr))
}
fn moment(w: &When) -> String {
    match w {
        When::Date(d) => d.format("%Y%m%d").to_string(),
        When::Floating(d) => d.format("%Y%m%dT%H%M%S").to_string(),
        When::Zoned { time, .. } => time
            .with_timezone(&Utc)
            .format("%Y%m%dT%H%M%SZ")
            .to_string(),
    }
}
fn one(c: &Component<'_>, name: &str) -> bool {
    c.properties
        .iter()
        .filter(|p| p.name.as_str().eq_ignore_ascii_case(name))
        .count()
        <= 1
}
pub(super) fn read(
    doc: &Component<'_>,
    c: &Component<'_>,
    times: &super::Parsed<super::Period>,
    zones: &mut zone::Zones<'_>,
) -> Option<Meeting> {
    if !one(doc, "METHOD")
        || ![
            "UID",
            "SEQUENCE",
            "DTSTAMP",
            "ORGANIZER",
            "RECURRENCE-ID",
            "DTSTART",
            "DTEND",
        ]
        .iter()
        .all(|p| one(c, p))
    {
        return None;
    }
    let method = match value(doc, "METHOD")?.to_ascii_uppercase().as_str() {
        "REQUEST" => Method::Request,
        "CANCEL" => Method::Cancel,
        _ => return None,
    };
    let uid = value(c, "UID")?;
    if uid.is_empty() || uid.len() > 768 || uid.chars().any(char::is_control) {
        return None;
    }
    let sequence = value(c, "SEQUENCE")
        .unwrap_or("0")
        .parse::<u32>()
        .ok()
        .filter(|i| *i <= i32::MAX as u32)?;
    let stamp = zone::datetime(value(c, "DTSTAMP")?.strip_suffix('Z')?)
        .ok()?
        .and_utc()
        .timestamp();
    let organizer = calendar_address(prop(c, "ORGANIZER")?)?;
    let mut attendees = c
        .properties
        .iter()
        .filter(|p| p.name.as_str().eq_ignore_ascii_case("ATTENDEE"))
        .filter_map(calendar_address)
        .collect::<Vec<_>>();
    attendees.sort();
    attendees.dedup();
    let (recurrence, recurrence_line, recurrence_zone) = if let Some(p) = prop(c, "RECURRENCE-ID") {
        if param(p, "RANGE").is_some() {
            return None;
        }
        let id = dates::moment(p, zones).ok()?;
        let mut definition = String::new();
        let parameter = if let Some(zone) = param(p, "TZID") {
            if zone.len() > 256
                || zone
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '"' | '\\' | '^'))
            {
                return None;
            }
            if let Some(source) = doc.components.iter().find(|z| {
                z.name.as_str().eq_ignore_ascii_case("VTIMEZONE") && value(z, "TZID") == Some(zone)
            }) {
                // Only send the observances needed to resolve this instance. Unrelated participants
                // and optional organizer-supplied attachments never enter the attendee's reply.
                definition.push_str("BEGIN:VTIMEZONE\r\n");
                definition.push_str(&prop(source, "TZID")?.to_string());
                for part in &source.components {
                    let name = part.name.as_str().to_ascii_uppercase();
                    if !matches!(name.as_str(), "STANDARD" | "DAYLIGHT") {
                        continue;
                    }
                    definition.push_str(&format!("BEGIN:{name}\r\n"));
                    for field in &part.properties {
                        if ["DTSTART", "TZOFFSETFROM", "TZOFFSETTO", "RRULE", "RDATE"]
                            .iter()
                            .any(|key| field.name.as_str().eq_ignore_ascii_case(key))
                        {
                            if field.val.as_str().chars().any(char::is_control) {
                                return None;
                            }
                            definition.push_str(&format!(
                                "{}:{}\r\n",
                                field.name.as_str().to_ascii_uppercase(),
                                field.val.as_str()
                            ));
                        }
                    }
                    definition.push_str(&format!("END:{name}\r\n"));
                }
                definition.push_str("END:VTIMEZONE\r\n");
            }
            format!(";TZID=\"{zone}\"")
        } else if matches!(&id, When::Date(_)) {
            ";VALUE=DATE".into()
        } else {
            String::new()
        };
        (
            moment(&id),
            format!("RECURRENCE-ID{parameter}:{}", p.val.as_str()),
            definition,
        )
    } else {
        (String::new(), String::new(), String::new())
    };
    let (start, end, timezone) = match times {
        Ok(p) => (
            moment(&p.start),
            p.end.as_ref().map(moment).unwrap_or_default(),
            match &p.start {
                When::Zoned { source, .. } => source.clone(),
                When::Date(_) => "DATE".into(),
                When::Floating(_) => "FLOATING".into(),
            },
        ),
        Err(_) if method == Method::Cancel && prop(c, "DTSTART").is_none() => {
            (String::new(), String::new(), String::new())
        }
        Err(_) => return None,
    };
    if method == Method::Request && attendees.is_empty() {
        return None;
    }
    Some(Meeting {
        method,
        uid: uid.into(),
        recurrence,
        recurrence_line,
        recurrence_zone,
        sequence,
        stamp,
        organizer,
        attendees,
        summary: value(c, "SUMMARY").unwrap_or_default().into(),
        location: value(c, "LOCATION").unwrap_or_default().into(),
        start,
        end,
        timezone,
    })
}
