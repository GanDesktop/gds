//! RFC 5545 iCalendar codec with RFC 7986 (`COLOR`, `CONFERENCE`, `NAME`) and RFC 5546 iTIP
//! (`METHOD`, `REPLY` generation) support.
//!
//! Reading unfolds content lines at the byte level before charset decoding (senders fold inside
//! multi-byte characters), bounds size and nesting, then maps `VEVENT`s onto the domain model.
//! Writing emits a canonical document folded at 75 octets on UTF-8 boundaries.
pub(super) mod read;
#[cfg(test)]
mod tests;
pub(super) mod vcs;
pub(super) mod write;
pub(super) mod zones;

use super::model::{CalendarEvent, CalendarId, ItipMethod, PartStat, Rgb};
use chrono::{DateTime, Utc};

/// Product identifier written into every document (RFC 5545 §3.7.3).
pub const PRODID: &str = "-//GanDesktop//GDS Calendar//EN";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IcsError {
    #[error("calendar data is larger than {limit} bytes")]
    TooLarge { limit: usize },
    #[error("unsupported or invalid charset {0:?}")]
    Charset(String),
    #[error("calendar data is nested deeper than {limit} components")]
    TooDeep { limit: usize },
    #[error("calendar data has more than {limit} components")]
    TooManyComponents { limit: usize },
    #[error("malformed calendar data: {0}")]
    Malformed(String),
    #[error("no VCALENDAR found")]
    NotCalendar,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ItipError {
    #[error("the event has no organizer to reply to")]
    NoOrganizer,
    #[error("{0} is not an attendee of this event")]
    NotInvited(String),
}

/// A parsed or to-be-written `VCALENDAR`. Several `VCALENDAR` objects in one stream are merged.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IcsDocument {
    pub method: Option<ItipMethod>,
    /// `NAME` (RFC 7986) or `X-WR-CALNAME`.
    pub name: Option<String>,
    /// Calendar-level `COLOR` / `X-APPLE-CALENDAR-COLOR` when given as hex or a known CSS name.
    pub color: Option<Rgb>,
    pub events: Vec<CalendarEvent>,
    /// Components or properties skipped while reading, in human-readable form.
    pub warnings: Vec<String>,
}

impl IcsDocument {
    #[must_use]
    pub fn new(method: Option<ItipMethod>, events: Vec<CalendarEvent>) -> Self {
        Self {
            method,
            events,
            ..Self::default()
        }
    }

    /// Parses UTF-8 (or BOM-prefixed UTF-8) calendar data; events are assigned to `calendar_id`.
    ///
    /// # Errors
    ///
    /// Fails when the data exceeds size or nesting bounds, is not valid UTF-8, or contains no
    /// well-formed `VCALENDAR`. Individual broken `VEVENT`s become `warnings` instead.
    pub fn parse(bytes: &[u8], calendar_id: &CalendarId) -> Result<Self, IcsError> {
        read::parse(bytes, None, calendar_id)
    }

    /// Like [`IcsDocument::parse`] with an explicit MIME `charset` label (iMIP attachments).
    ///
    /// # Errors
    ///
    /// See [`IcsDocument::parse`]; additionally fails for unknown charset labels.
    pub fn parse_with_charset(
        bytes: &[u8],
        charset: &str,
        calendar_id: &CalendarId,
    ) -> Result<Self, IcsError> {
        read::parse(bytes, Some(charset), calendar_id)
    }

    /// Canonical RFC 5545 text with CRLF line endings, generated `VTIMEZONE`s for every IANA
    /// zone in use, and 75-octet folding.
    #[must_use]
    pub fn to_ics(&self) -> String {
        write::document(self)
    }
}

impl CalendarEvent {
    /// RFC 5546 §3.2.3 `METHOD:REPLY` carrying `attendee`'s new participation status.
    ///
    /// # Errors
    ///
    /// Fails when the event has no organizer or `attendee` is not on the attendee list.
    pub fn itip_reply(
        &self,
        attendee: &str,
        partstat: PartStat,
        now: DateTime<Utc>,
    ) -> Result<IcsDocument, ItipError> {
        let organizer = self.organizer.clone().ok_or(ItipError::NoOrganizer)?;
        let mut me = self
            .attendee(attendee)
            .cloned()
            .ok_or_else(|| ItipError::NotInvited(attendee.to_owned()))?;
        me.partstat = partstat;
        me.rsvp = false;
        let mut reply = CalendarEvent::new(
            self.uid.clone(),
            self.calendar_id.clone(),
            self.summary.clone(),
            self.timing.clone(),
        );
        reply.recurrence_id = self.recurrence_id;
        reply.recurrence = if self.recurrence_id.is_none() {
            self.recurrence.clone()
        } else {
            None
        };
        reply.location = self.location.clone();
        reply.sequence = self.sequence;
        reply.status = self.status;
        reply.organizer = Some(organizer);
        reply.attendees = vec![me];
        reply.itip_method = Some(ItipMethod::Reply);
        reply.last_modified = Some(now);
        Ok(IcsDocument::new(Some(ItipMethod::Reply), vec![reply]))
    }
}
