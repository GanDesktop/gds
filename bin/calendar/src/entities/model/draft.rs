//! Editable event drafts (create / edit dialogs, quick-add) and edit scopes for recurring series.
use super::{
    AlarmTrigger, CalendarEvent, CalendarId, EventStatus, EventTiming, OccurrenceKey, Participant,
    RecurrenceRule, RecurrenceSpec, RuleError,
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DraftError {
    #[error("the event needs a title")]
    EmptySummary,
    #[error("the event must end after it starts")]
    EndNotAfterStart,
    #[error("unknown time zone {0:?}")]
    UnknownZone(String),
    #[error("conference link must be an http(s) URL")]
    ConferenceUrl,
    #[error(transparent)]
    Rule(#[from] RuleError),
}

/// Repeat choices offered by the editor; anything else round-trips as `Custom`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum RepeatPreset {
    #[default]
    None,
    Daily,
    Weekdays,
    Weekly,
    Biweekly,
    Monthly,
    Yearly,
    Custom(RecurrenceRule),
}

impl RepeatPreset {
    const PRESETS: [(Self, &'static str); 6] = [
        (Self::Daily, "FREQ=DAILY"),
        (Self::Weekdays, "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR"),
        (Self::Weekly, "FREQ=WEEKLY"),
        (Self::Biweekly, "FREQ=WEEKLY;INTERVAL=2"),
        (Self::Monthly, "FREQ=MONTHLY"),
        (Self::Yearly, "FREQ=YEARLY"),
    ];

    #[must_use]
    pub fn rule(&self) -> Option<RecurrenceRule> {
        let text = match self {
            Self::None => return None,
            Self::Custom(rule) => return Some(rule.clone()),
            preset => Self::PRESETS
                .iter()
                .find(|(p, _)| p == preset)
                .map(|(_, text)| *text)?,
        };
        Some(
            text.parse()
                .expect("built-in repeat presets are valid RRULE values"),
        )
    }

    #[must_use]
    pub fn from_rule(rule: Option<&RecurrenceRule>) -> Self {
        let Some(rule) = rule else {
            return Self::None;
        };
        Self::PRESETS
            .iter()
            .find(|(_, text)| *text == rule.as_str())
            .map_or_else(|| Self::Custom(rule.clone()), |(preset, _)| preset.clone())
    }

    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::None => "Does not repeat".to_owned(),
            Self::Daily => "Daily".to_owned(),
            Self::Weekdays => "Every weekday".to_owned(),
            Self::Weekly => "Weekly".to_owned(),
            Self::Biweekly => "Every 2 weeks".to_owned(),
            Self::Monthly => "Monthly".to_owned(),
            Self::Yearly => "Yearly".to_owned(),
            Self::Custom(rule) => rule.describe(),
        }
    }
}

/// Which part of a recurring series an edit or delete applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditScope {
    /// The master and therefore every instance without its own override.
    Series,
    /// One instance, identified by its original start: written as a `RECURRENCE-ID` override
    /// (edit) or an `EXDATE` (delete).
    Occurrence(OccurrenceKey),
    /// The instance and all later ones: the series ends before it (`UNTIL`) and a new series
    /// with a fresh UID starts there.
    ThisAndFollowing(OccurrenceKey),
}

/// User-editable fields of an event. Identity (`uid`, `sequence`, people, raw source) stays on
/// the stored `CalendarEvent` and is carried over by `CalendarStore` edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventDraft {
    pub calendar_id: CalendarId,
    pub summary: String,
    pub description: String,
    pub location: String,
    /// Empty when the event has no conference link.
    pub conference_url: String,
    pub categories: Vec<String>,
    pub timing: EventTiming,
    pub repeat: RepeatPreset,
    pub alarms: Vec<AlarmTrigger>,
    pub attendees: Vec<Participant>,
    pub status: EventStatus,
}

impl EventDraft {
    #[must_use]
    pub fn new(calendar_id: CalendarId, timing: EventTiming) -> Self {
        Self {
            calendar_id,
            summary: String::new(),
            description: String::new(),
            location: String::new(),
            conference_url: String::new(),
            categories: Vec::new(),
            timing,
            repeat: RepeatPreset::None,
            alarms: Vec::new(),
            attendees: Vec::new(),
            status: EventStatus::Confirmed,
        }
    }

    #[must_use]
    pub fn from_event(event: &CalendarEvent) -> Self {
        Self {
            calendar_id: event.calendar_id.clone(),
            summary: event.summary.clone(),
            description: event.description.clone(),
            location: event.location.clone(),
            conference_url: event.conference_url.clone().unwrap_or_default(),
            categories: event.categories.clone(),
            timing: event.timing.clone(),
            repeat: RepeatPreset::from_rule(
                event.recurrence.as_ref().and_then(|r| r.rule.as_ref()),
            ),
            alarms: event.alarms.clone(),
            attendees: event.attendees.clone(),
            status: event.status,
        }
    }

    /// # Errors
    ///
    /// Returns the first problem that would make the saved event invalid: an empty title, an
    /// end not after the start, an unknown `TZID`, or a non-http(s) conference link.
    pub fn validate(&self) -> Result<(), DraftError> {
        if self.summary.trim().is_empty() {
            return Err(DraftError::EmptySummary);
        }
        if self.timing.duration() <= chrono::Duration::zero() {
            return Err(DraftError::EndNotAfterStart);
        }
        if let EventTiming::Zoned { tzid, start, end } = &self.timing
            && self.timing.zone().is_none()
            && start.offset() != end.offset()
        {
            return Err(DraftError::UnknownZone(tzid.clone()));
        }
        let url = self.conference_url.trim();
        if !url.is_empty() && !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(DraftError::ConferenceUrl);
        }
        Ok(())
    }

    /// Copies the draft's editable fields onto `event` (recurrence handled by the caller).
    pub(crate) fn apply_fields(&self, event: &mut CalendarEvent) {
        event.calendar_id = self.calendar_id.clone();
        event.summary = self.summary.trim().to_owned();
        event.description = self.description.clone();
        event.location = self.location.trim().to_owned();
        let url = self.conference_url.trim();
        event.conference_url = (!url.is_empty()).then(|| url.to_owned());
        event.categories = self.categories.clone();
        event.timing = self.timing.clone();
        event.alarms = self.alarms.clone();
        event.attendees = self.attendees.clone();
        event.status = self.status;
    }

    /// Recurrence for a series master, keeping `RDATE`/`EXDATE` of an unchanged rule.
    pub(crate) fn recurrence(&self, previous: Option<&RecurrenceSpec>) -> Option<RecurrenceSpec> {
        let rule = self.repeat.rule()?;
        let mut spec = previous.cloned().unwrap_or_default();
        if spec.rule.as_ref() != Some(&rule) {
            spec.rdates.clear();
        }
        spec.rule = Some(rule);
        Some(spec)
    }
}
