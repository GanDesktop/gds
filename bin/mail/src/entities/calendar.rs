//! Read-only RFC 5545 metadata. The original MIME payload is kept separately for exact export.
mod dates;
pub(crate) mod dav;
pub(crate) mod scheduling;
#[cfg(test)]
mod tests;
mod zone;
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime};
use icalendar::parser::{Component, Property};
use std::sync::{Arc, OnceLock};

#[derive(Debug, Clone)]
pub(crate) enum Issue {
    Invalid,
    Limit,
    UnknownZone(String),
    Transfer,
}
pub(crate) type Parsed<T> = Result<T, Issue>;
#[derive(Debug, Clone, Eq, PartialEq)]
pub(crate) enum When {
    Date(NaiveDate),
    Floating(NaiveDateTime),
    Zoned {
        source: String,
        time: DateTime<FixedOffset>,
    },
}
#[derive(Debug, Clone)]
pub(crate) struct Period {
    pub start: When,
    pub end: Option<When>,
}
#[derive(Debug, Clone)]
pub(crate) struct Event {
    pub summary: String,
    pub location: String,
    pub organizer: String,
    pub times: Parsed<Period>,
    pub repeats: bool,
    pub meeting: Option<scheduling::Meeting>,
}
#[derive(Debug)]
pub(crate) struct Invitation {
    pub bytes: Arc<[u8]>,
    pub encoded: bool,
    charset: Option<String>,
    parsed: OnceLock<Parsed<Vec<Event>>>,
}
impl Invitation {
    pub(crate) fn new(bytes: Arc<[u8]>, encoded: bool, charset: Option<String>) -> Self {
        Self {
            bytes,
            encoded,
            charset,
            parsed: OnceLock::new(),
        }
    }
    pub(crate) fn events(&self) -> &Parsed<Vec<Event>> {
        self.parsed.get_or_init(|| {
            if self.encoded {
                Err(Issue::Transfer)
            } else {
                parse(&self.bytes, self.charset.as_deref())
            }
        })
    }
}
pub(crate) fn matches(mime: &str, filename: Option<&str>) -> bool {
    mime.eq_ignore_ascii_case("text/calendar")
        || filename
            .and_then(|f| f.rsplit_once('.'))
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("ics"))
}
fn prop<'a>(c: &'a Component<'_>, name: &str) -> Option<&'a Property<'a>> {
    c.properties
        .iter()
        .find(|p| p.name.as_str().eq_ignore_ascii_case(name))
}
fn value<'a>(c: &'a Component<'_>, name: &str) -> Option<&'a str> {
    prop(c, name).map(|p| p.val.as_str())
}
fn param<'a>(p: &'a Property<'_>, name: &str) -> Option<&'a str> {
    p.params
        .iter()
        .find(|p| p.key.as_str().eq_ignore_ascii_case(name))
        .and_then(|p| p.val.as_ref())
        .map(|v| v.as_str())
}
fn text(bytes: &[u8], charset: Option<&str>) -> Parsed<String> {
    if bytes.len() > 1024 * 1024 {
        return Err(Issue::Limit);
    }
    // Unfold before decoding: real senders sometimes fold inside a UTF-8 character.
    let mut unfolded = Vec::with_capacity(bytes.len());
    for line in bytes.split_inclusive(|&c| c == b'\n') {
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
    let encoding = charset
        .map_or(Some(encoding_rs::UTF_8), |s| {
            encoding_rs::Encoding::for_label(s.as_bytes())
        })
        .ok_or(Issue::Invalid)?;
    let decoded = encoding
        .decode_without_bom_handling_and_without_replacement(&unfolded)
        .ok_or(Issue::Invalid)?;
    let mut stack = Vec::new();
    let mut n = 0;
    for line in decoded.trim_start_matches('\u{feff}').lines() {
        if line.trim().is_empty() {
            continue;
        }
        if let Some((key, name)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("BEGIN") {
                if stack.len() >= 12 || n >= 512 {
                    return Err(Issue::Limit);
                }
                n += 1;
                stack.push(name);
            } else if key.eq_ignore_ascii_case("END") {
                if stack.pop().is_none_or(|s| !s.eq_ignore_ascii_case(name)) {
                    return Err(Issue::Invalid);
                }
            } else if stack.is_empty() {
                return Err(Issue::Invalid);
            }
        } else {
            return Err(Issue::Invalid);
        }
    }
    if !stack.is_empty() {
        return Err(Issue::Invalid);
    }
    Ok(decoded.trim_start_matches('\u{feff}').to_owned())
}
fn parse(bytes: &[u8], charset: Option<&str>) -> Parsed<Vec<Event>> {
    let source = text(bytes, charset)?;
    let docs = icalendar::parser::read_calendar_simple(&source).map_err(|_| Issue::Invalid)?;
    let mut result = Vec::new();
    for doc in docs {
        if !doc.name.as_str().eq_ignore_ascii_case("VCALENDAR") {
            return Err(Issue::Invalid);
        }
        let mut zones = zone::Zones::new(&doc);
        for c in doc
            .components
            .iter()
            .filter(|c| c.name.as_str().eq_ignore_ascii_case("VEVENT"))
        {
            if result.len() >= 128 {
                return Err(Issue::Limit);
            }
            let organizer = prop(c, "ORGANIZER")
                .map(|p| {
                    let raw = p.val.as_str();
                    let addr = raw
                        .get(..7)
                        .filter(|s| s.eq_ignore_ascii_case("mailto:"))
                        .map_or(raw, |_| &raw[7..]);
                    match param(p, "CN") {
                        Some(cn) if cn != addr => format!("{cn} <{addr}>"),
                        _ => addr.to_owned(),
                    }
                })
                .unwrap_or_default();
            let times = dates::period(c, &mut zones);
            let meeting = scheduling::read(&doc, c, &times, &mut zones);
            result.push(Event {
                meeting,
                summary: value(c, "SUMMARY").unwrap_or_default().to_owned(),
                location: value(c, "LOCATION").unwrap_or_default().to_owned(),
                organizer,
                times,
                repeats: prop(c, "RRULE").is_some() || prop(c, "RDATE").is_some(),
            });
        }
    }
    if result.is_empty() {
        Err(Issue::Invalid)
    } else {
        Ok(result)
    }
}
