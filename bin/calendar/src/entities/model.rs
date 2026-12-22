//! Calendar domain model: collections, events, participants, alarms, and occurrence identity.
//!
//! Everything here is plain data parsed once at the boundary (`ics`, `vdir`, `quick_add`) and then
//! trusted by the layout, reminder, and UI layers.
mod collection;
mod draft;
pub mod recurrence_form;
pub(super) mod rule;

#[allow(unused_imports)]
pub use collection::{CalendarCollection, CalendarColor, PaletteRole, Rgb, SourceKind};
#[allow(unused_imports)]
pub use draft::{DraftError, EditScope, EventDraft, RepeatPreset};
#[allow(unused_imports)]
pub use recurrence_form::*;
#[allow(unused_imports)]
pub use rule::{RecurrenceRule, RuleError};

use chrono::{
    DateTime, Duration, FixedOffset, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone,
    Utc,
};
use chrono_tz::Tz;
use std::fmt;
use std::str::FromStr;

/// Rejected identifier or value at a domain boundary.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelError {
    #[error("calendar id must be 1-64 characters of a-z, 0-9, '-' or '_': {0:?}")]
    CalendarId(String),
    #[error("event UID must be 1-1024 printable characters")]
    EventUid,
    #[error("color must be #RRGGBB: {0:?}")]
    Color(String),
}

/// Stable collection identifier; equal to the vdir collection directory name (slug).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CalendarId(String);

impl CalendarId {
    const MAX_LEN: usize = 64;

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Derives a slug from a free-form display name (`"Wayland OSS"` -> `wayland-oss`).
    /// Names without any ASCII alphanumerics fall back to `calendar`.
    #[must_use]
    pub fn slugify(name: &str) -> Self {
        let mut slug = String::new();
        for c in name.chars() {
            if c.is_ascii_alphanumeric() {
                slug.push(c.to_ascii_lowercase());
            } else if !slug.is_empty() && !slug.ends_with('-') {
                slug.push('-');
            }
            if slug.len() >= Self::MAX_LEN {
                break;
            }
        }
        let slug = slug.trim_end_matches('-');
        Self(if slug.is_empty() {
            "calendar".to_owned()
        } else {
            slug.to_owned()
        })
    }
}

impl FromStr for CalendarId {
    type Err = ModelError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let valid = !s.is_empty()
            && s.len() <= Self::MAX_LEN
            && !s.starts_with(['.', '-'])
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        if valid {
            Ok(Self(s.to_owned()))
        } else {
            Err(ModelError::CalendarId(s.to_owned()))
        }
    }
}

impl fmt::Display for CalendarId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// RFC 5545 `UID`, unique per calendar resource (a master plus its `RECURRENCE-ID` overrides).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EventUid(String);

impl EventUid {
    const MAX_LEN: usize = 1024;

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Fresh globally unique UID for user-created events.
    #[must_use]
    pub fn generate() -> Self {
        Self(format!("{}@gds-calendar", uuid::Uuid::new_v4()))
    }
}

impl FromStr for EventUid {
    type Err = ModelError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if s.is_empty() || s.len() > Self::MAX_LEN || s.chars().any(char::is_control) {
            return Err(ModelError::EventUid);
        }
        Ok(Self(s.to_owned()))
    }
}

impl fmt::Display for EventUid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Identity of one recurrence instance: its *original* start (`RECURRENCE-ID`, `EXDATE`, `RDATE`).
/// Instants compare in UTC so `TZID=Europe/Berlin:...T100000` and `...T090000Z` match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum OccurrenceKey {
    Date(NaiveDate),
    Floating(NaiveDateTime),
    Instant(DateTime<Utc>),
}

impl OccurrenceKey {
    /// Calendar date of the key as seen in `display`.
    #[must_use]
    pub fn date_in(&self, display: Tz) -> NaiveDate {
        match self {
            Self::Date(d) => *d,
            Self::Floating(dt) => dt.date(),
            Self::Instant(dt) => dt.with_timezone(&display).date_naive(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum EventStatus {
    #[default]
    Confirmed,
    Tentative,
    Cancelled,
}

/// When an event happens, in the form its source declared (RFC 5545 §3.3.4/§3.3.5).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EventTiming {
    /// `VALUE=DATE`; `end_exclusive` follows RFC 5545 `DTEND` semantics (one-day event: end = start + 1).
    AllDay {
        start: NaiveDate,
        end_exclusive: NaiveDate,
    },
    /// Wall-clock time without zone; shown at the same clock time in every display zone.
    Floating {
        start: NaiveDateTime,
        end: NaiveDateTime,
    },
    /// Absolute instants. `tzid` is the source zone (`UTC`, an IANA name, or a custom `VTIMEZONE`
    /// id); recurrence expands in that zone's wall clock when it resolves to an IANA zone.
    Zoned {
        start: DateTime<FixedOffset>,
        end: DateTime<FixedOffset>,
        tzid: String,
    },
}

impl EventTiming {
    /// Zoned timing in an IANA zone, resolving DST gaps forward and folds to the earlier instant.
    #[must_use]
    pub fn zoned(zone: Tz, start: NaiveDateTime, end: NaiveDateTime) -> Self {
        Self::Zoned {
            start: resolve_local(zone, start).fixed_offset(),
            end: resolve_local(zone, end).fixed_offset(),
            tzid: zone.name().to_owned(),
        }
    }

    #[must_use]
    pub fn is_all_day(&self) -> bool {
        matches!(self, Self::AllDay { .. })
    }

    /// Identity of this timing's start, as used by `RECURRENCE-ID` / `EXDATE`.
    #[must_use]
    pub fn key(&self) -> OccurrenceKey {
        match self {
            Self::AllDay { start, .. } => OccurrenceKey::Date(*start),
            Self::Floating { start, .. } => OccurrenceKey::Floating(*start),
            Self::Zoned { start, .. } => OccurrenceKey::Instant(start.with_timezone(&Utc)),
        }
    }

    #[must_use]
    pub fn duration(&self) -> Duration {
        match self {
            Self::AllDay {
                start,
                end_exclusive,
            } => end_exclusive.signed_duration_since(*start),
            Self::Floating { start, end } => end.signed_duration_since(*start),
            Self::Zoned { start, end, .. } => end.signed_duration_since(*start),
        }
    }

    /// IANA zone named by `tzid`, if any (`UTC` included).
    #[must_use]
    pub fn zone(&self) -> Option<Tz> {
        match self {
            Self::Zoned { tzid, .. } => tzid.trim_start_matches('/').parse().ok(),
            Self::AllDay { .. } | Self::Floating { .. } => None,
        }
    }

    /// Resolves the timing into the user's display zone.
    #[must_use]
    pub fn in_zone(&self, display: Tz) -> OccurrenceSpan {
        match self {
            Self::AllDay {
                start,
                end_exclusive,
            } => OccurrenceSpan::AllDay {
                start: *start,
                end_exclusive: *end_exclusive,
            },
            Self::Floating { start, end } => OccurrenceSpan::Timed {
                start: resolve_local(display, *start),
                end: resolve_local(display, *end),
            },
            Self::Zoned { start, end, .. } => OccurrenceSpan::Timed {
                start: start.with_timezone(&display),
                end: end.with_timezone(&display),
            },
        }
    }

    /// Same kind of timing moved so that it starts at `start` (keeps duration and zone).
    #[must_use]
    pub fn shifted_to(&self, start: OccurrenceKey) -> Option<Self> {
        let duration = self.duration();
        match (self, start) {
            (Self::AllDay { .. }, OccurrenceKey::Date(d)) => Some(Self::AllDay {
                start: d,
                end_exclusive: d.checked_add_signed(duration)?,
            }),
            (Self::Floating { .. }, OccurrenceKey::Floating(s)) => Some(Self::Floating {
                start: s,
                end: s.checked_add_signed(duration)?,
            }),
            (
                Self::Zoned {
                    tzid, start: old, ..
                },
                OccurrenceKey::Instant(s),
            ) => {
                let start = match self.zone() {
                    Some(zone) => s.with_timezone(&zone).fixed_offset(),
                    None => s.with_timezone(old.offset()),
                };
                Some(Self::Zoned {
                    start,
                    end: start.checked_add_signed(duration)?,
                    tzid: tzid.clone(),
                })
            }
            _ => None,
        }
    }
}

/// An occurrence resolved into the display zone; the shape every view lays out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OccurrenceSpan {
    AllDay {
        start: NaiveDate,
        end_exclusive: NaiveDate,
    },
    Timed {
        start: DateTime<Tz>,
        end: DateTime<Tz>,
    },
}

impl OccurrenceSpan {
    #[must_use]
    pub fn first_day(&self) -> NaiveDate {
        match self {
            Self::AllDay { start, .. } => *start,
            Self::Timed { start, .. } => start.date_naive(),
        }
    }

    /// Last calendar day touched (inclusive). A timed event ending exactly at midnight does not
    /// touch the following day.
    #[must_use]
    pub fn last_day(&self) -> NaiveDate {
        match self {
            Self::AllDay {
                start,
                end_exclusive,
            } => end_exclusive.pred_opt().unwrap_or(*start).max(*start),
            Self::Timed { start, end } => {
                let end_day = end.date_naive();
                if end > start && end.time() == NaiveTime::MIN {
                    end_day
                        .pred_opt()
                        .unwrap_or(end_day)
                        .max(start.date_naive())
                } else {
                    end_day.max(start.date_naive())
                }
            }
        }
    }

    #[must_use]
    pub fn covers(&self, day: NaiveDate) -> bool {
        self.first_day() <= day && day <= self.last_day()
    }

    /// Spans more than one calendar day (all-day events always render in header lanes).
    #[must_use]
    pub fn is_multi_day(&self) -> bool {
        self.first_day() != self.last_day()
    }

    /// Absolute start; all-day events start at local midnight of `display`.
    #[must_use]
    pub fn start_utc(&self, display: Tz) -> DateTime<Utc> {
        match self {
            Self::AllDay { start, .. } => {
                resolve_local(display, start.and_time(NaiveTime::MIN)).with_timezone(&Utc)
            }
            Self::Timed { start, .. } => start.with_timezone(&Utc),
        }
    }

    #[must_use]
    pub fn end_utc(&self, display: Tz) -> DateTime<Utc> {
        match self {
            Self::AllDay { end_exclusive, .. } => {
                resolve_local(display, end_exclusive.and_time(NaiveTime::MIN)).with_timezone(&Utc)
            }
            Self::Timed { end, .. } => end.with_timezone(&Utc),
        }
    }
}

/// Maps a wall-clock time to an instant: folds pick the earlier instant, gaps move forward by
/// the gap length (RFC 5545 §3.3.5 "nonexistent local time" rule).
#[must_use]
pub fn resolve_local(zone: Tz, wall: NaiveDateTime) -> DateTime<Tz> {
    match zone.from_local_datetime(&wall) {
        LocalResult::Single(dt) | LocalResult::Ambiguous(dt, _) => dt,
        LocalResult::None => {
            // Probe forward in 15-minute steps; real-world gaps never exceed a few hours.
            (1..=16)
                .find_map(|step| {
                    zone.from_local_datetime(&(wall + Duration::minutes(15 * step)))
                        .earliest()
                })
                .unwrap_or_else(|| zone.from_utc_datetime(&wall))
        }
    }
}

/// `RRULE` + `RDATE` + `EXDATE` of a recurring master component.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct RecurrenceSpec {
    pub rule: Option<RecurrenceRule>,
    pub rdates: Vec<OccurrenceKey>,
    pub exdates: Vec<OccurrenceKey>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PartStat {
    #[default]
    NeedsAction,
    Accepted,
    Tentative,
    Declined,
}

impl PartStat {
    /// RFC 5545 `PARTSTAT` parameter value.
    #[must_use]
    pub fn as_ical(self) -> &'static str {
        match self {
            Self::NeedsAction => "NEEDS-ACTION",
            Self::Accepted => "ACCEPTED",
            Self::Tentative => "TENTATIVE",
            Self::Declined => "DECLINED",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ParticipantRole {
    Chair,
    #[default]
    Required,
    Optional,
    NonParticipant,
}

/// `ORGANIZER` or `ATTENDEE`. `address` is the bare calendar address without `mailto:`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Participant {
    pub address: String,
    pub common_name: Option<String>,
    pub role: ParticipantRole,
    pub partstat: PartStat,
    pub rsvp: bool,
}

impl Participant {
    #[must_use]
    pub fn new(address: impl Into<String>) -> Self {
        Self {
            address: address.into(),
            common_name: None,
            role: ParticipantRole::Required,
            partstat: PartStat::NeedsAction,
            rsvp: false,
        }
    }

    /// `CN` when present, otherwise the address.
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.common_name
            .as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or(&self.address)
    }

    #[must_use]
    pub fn is(&self, address: &str) -> bool {
        self.address
            .eq_ignore_ascii_case(address.trim().trim_start_matches("mailto:"))
    }
}

/// RFC 5546 iTIP method of the document an event came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItipMethod {
    Publish,
    Request,
    Reply,
    Add,
    Cancel,
    Refresh,
    Counter,
    DeclineCounter,
}

impl ItipMethod {
    #[must_use]
    pub fn as_ical(self) -> &'static str {
        match self {
            Self::Publish => "PUBLISH",
            Self::Request => "REQUEST",
            Self::Reply => "REPLY",
            Self::Add => "ADD",
            Self::Cancel => "CANCEL",
            Self::Refresh => "REFRESH",
            Self::Counter => "COUNTER",
            Self::DeclineCounter => "DECLINECOUNTER",
        }
    }
}

impl FromStr for ItipMethod {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.trim().to_ascii_uppercase().as_str() {
            "PUBLISH" => Self::Publish,
            "REQUEST" => Self::Request,
            "REPLY" => Self::Reply,
            "ADD" => Self::Add,
            "CANCEL" => Self::Cancel,
            "REFRESH" => Self::Refresh,
            "COUNTER" => Self::Counter,
            "DECLINECOUNTER" => Self::DeclineCounter,
            _ => return Err(()),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AlarmAnchor {
    #[default]
    Start,
    End,
}

/// `VALARM` `TRIGGER` (RFC 5545 §3.8.6.3). Only display alarms are modelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlarmTrigger {
    /// Negative `offset` fires before the anchor (`-PT15M`).
    Relative {
        offset: Duration,
        anchor: AlarmAnchor,
    },
    Absolute(DateTime<Utc>),
}

impl AlarmTrigger {
    /// `minutes` before the start (`!15m` in quick-add, the default reminder setting).
    #[must_use]
    pub fn before_start(minutes: i64) -> Self {
        Self::Relative {
            offset: -Duration::minutes(minutes),
            anchor: AlarmAnchor::Start,
        }
    }

    /// Instant this alarm fires for one occurrence.
    #[must_use]
    pub fn fire_at(&self, span: &OccurrenceSpan, display: Tz) -> DateTime<Utc> {
        match self {
            Self::Relative {
                offset,
                anchor: AlarmAnchor::Start,
            } => span.start_utc(display) + *offset,
            Self::Relative {
                offset,
                anchor: AlarmAnchor::End,
            } => span.end_utc(display) + *offset,
            Self::Absolute(at) => *at,
        }
    }

    /// Minutes before the start for start-anchored, non-positive offsets (UI reminder pickers).
    #[must_use]
    pub fn minutes_before_start(&self) -> Option<i64> {
        match self {
            Self::Relative {
                offset,
                anchor: AlarmAnchor::Start,
            } if *offset <= Duration::zero() => Some(-offset.num_minutes()),
            Self::Relative { .. } | Self::Absolute(_) => None,
        }
    }
}

/// One `VEVENT`: either a series master / single event (`recurrence_id == None`) or an override
/// of one instance of the master with the same `uid`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarEvent {
    pub uid: EventUid,
    pub calendar_id: CalendarId,
    pub summary: String,
    pub description: String,
    pub location: String,
    pub conference_url: Option<String>,
    pub categories: Vec<String>,
    pub status: EventStatus,
    pub timing: EventTiming,
    pub recurrence: Option<RecurrenceSpec>,
    pub recurrence_id: Option<OccurrenceKey>,
    pub organizer: Option<Participant>,
    pub attendees: Vec<Participant>,
    pub itip_method: Option<ItipMethod>,
    pub alarms: Vec<AlarmTrigger>,
    pub sequence: u32,
    /// RFC 7986 per-event `COLOR` override, when present.
    pub color: Option<Rgb>,
    pub last_modified: Option<DateTime<Utc>>,
    /// Source text of the component as read from disk or an invitation.
    pub raw_ics: Option<String>,
}

impl CalendarEvent {
    /// Minimal confirmed event with no recurrence, people, or alarms.
    #[must_use]
    pub fn new(
        uid: EventUid,
        calendar_id: CalendarId,
        summary: impl Into<String>,
        timing: EventTiming,
    ) -> Self {
        Self {
            uid,
            calendar_id,
            summary: summary.into(),
            description: String::new(),
            location: String::new(),
            conference_url: None,
            categories: Vec::new(),
            status: EventStatus::Confirmed,
            timing,
            recurrence: None,
            recurrence_id: None,
            organizer: None,
            attendees: Vec::new(),
            itip_method: None,
            alarms: Vec::new(),
            sequence: 0,
            color: None,
            last_modified: None,
            raw_ics: None,
        }
    }

    #[must_use]
    pub fn is_recurring(&self) -> bool {
        self.recurrence.is_some()
    }

    #[must_use]
    pub fn is_override(&self) -> bool {
        self.recurrence_id.is_some()
    }

    #[must_use]
    pub fn attendee(&self, address: &str) -> Option<&Participant> {
        self.attendees.iter().find(|a| a.is(address))
    }

    /// An invitation awaiting the given user's answer (`METHOD:REQUEST`, listed as attendee).
    #[must_use]
    pub fn awaits_reply_from(&self, address: &str) -> bool {
        self.organizer.as_ref().is_some_and(|o| !o.is(address))
            && self
                .attendee(address)
                .is_some_and(|a| a.partstat == PartStat::NeedsAction)
    }

    /// Text used by full-text search: summary, location, description, categories, people.
    pub fn search_haystack(&self) -> impl Iterator<Item = &str> {
        [
            self.summary.as_str(),
            self.location.as_str(),
            self.description.as_str(),
        ]
        .into_iter()
        .chain(self.categories.iter().map(String::as_str))
        .chain(self.organizer.iter().chain(&self.attendees).flat_map(|p| {
            [
                p.address.as_str(),
                p.common_name.as_deref().unwrap_or_default(),
            ]
        }))
    }
}
