//! In-memory source of truth for collections and events.
//!
//! Every mutating operation validates its input, updates the store atomically in memory, and
//! returns a [`ChangeSet`] listing the resources that must be written or deleted on disk.
//! `ThisAndFollowing` splits via `UNTIL` truncation + a new `UID` rather than `RANGE=THISANDFUTURE`,
//! which many CalDAV servers ignore.
use super::ics::{IcsDocument, ItipError};
use super::layout::EventQuery;
use super::model::{
    CalendarCollection, CalendarEvent, CalendarId, DraftError, EditScope, EventDraft, EventUid,
    ItipMethod, OccurrenceKey, PartStat, RecurrenceSpec,
};
use super::recurrence::{DateWindow, EventOccurrence};
use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use std::collections::HashSet;
use std::sync::Arc;

/// Identifies one `.ics` resource in a vdir collection (a master plus its `RECURRENCE-ID` overrides).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResourceRef {
    pub calendar_id: CalendarId,
    pub uid: EventUid,
}

/// Resources touched by a [`CalendarStore`] mutation, ready to hand to [`super::VdirRepository::persist`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeSet {
    pub upserts: Vec<ResourceRef>,
    pub removals: Vec<ResourceRef>,
}

impl ChangeSet {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.upserts.is_empty() && self.removals.is_empty()
    }

    pub fn merge(&mut self, other: Self) {
        for item in other.upserts {
            if !self.upserts.contains(&item) {
                self.upserts.push(item);
            }
        }
        for item in other.removals {
            if !self.removals.contains(&item) {
                self.removals.push(item);
            }
        }
    }
}

/// Result of replying to an iTIP invitation: the local store change plus the outgoing `METHOD:REPLY`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RsvpOutcome {
    pub changes: ChangeSet,
    pub reply: IcsDocument,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    #[error("unknown calendar {0}")]
    UnknownCalendar(CalendarId),
    #[error("calendar {0} is read-only")]
    ReadOnlyCalendar(CalendarId),
    #[error("event {0} not found")]
    EventNotFound(EventUid),
    #[error("event {0} already exists")]
    DuplicateUid(EventUid),
    #[error(transparent)]
    Draft(#[from] DraftError),
    #[error(transparent)]
    Itip(#[from] ItipError),
}

/// Collection and event catalog shared by views, search, reminders, and vdir persistence.
#[derive(Debug, Clone, Default)]
pub struct CalendarStore {
    collections: Vec<CalendarCollection>,
    events: Vec<Arc<CalendarEvent>>,
}

impl CalendarStore {
    #[must_use]
    pub fn new(collections: Vec<CalendarCollection>, events: Vec<CalendarEvent>) -> Self {
        Self {
            collections,
            events: events.into_iter().map(Arc::new).collect(),
        }
    }

    #[must_use]
    pub fn collections(&self) -> &[CalendarCollection] {
        &self.collections
    }

    #[must_use]
    pub fn collection(&self, id: &CalendarId) -> Option<&CalendarCollection> {
        self.collections.iter().find(|c| &c.id == id)
    }

    /// Toggles visibility of `id`; returns `false` if no collection matches.
    pub fn set_visible(&mut self, id: &CalendarId, visible: bool) -> bool {
        let Some(collection) = self.collections.iter_mut().find(|c| &c.id == id) else {
            return false;
        };
        collection.visible = visible;
        true
    }

    /// Adds a collection or updates an existing one with the same `id`.
    pub fn upsert_collection(&mut self, collection: CalendarCollection) {
        if let Some(existing) = self.collections.iter_mut().find(|c| c.id == collection.id) {
            *existing = collection;
        } else {
            self.collections.push(collection);
        }
    }

    /// Removes a collection and all events belonging to it.
    pub fn remove_collection(&mut self, id: &CalendarId) -> Option<CalendarCollection> {
        let pos = self.collections.iter().position(|c| &c.id == id)?;
        self.events.retain(|e| &e.calendar_id != id);
        Some(self.collections.remove(pos))
    }

    #[must_use]
    pub fn events(&self) -> &[Arc<CalendarEvent>] {
        &self.events
    }

    /// Number of distinct event UIDs in `calendar_id` (counts a recurring series once).
    #[must_use]
    pub fn event_count(&self, calendar_id: &CalendarId) -> usize {
        let unique: HashSet<&str> = self
            .events
            .iter()
            .filter(|e| &e.calendar_id == calendar_id)
            .map(|e| e.uid.as_str())
            .collect();
        unique.len()
    }

    #[must_use]
    pub fn find(
        &self,
        uid: &EventUid,
        recurrence_id: Option<OccurrenceKey>,
    ) -> Option<Arc<CalendarEvent>> {
        self.events
            .iter()
            .find(|e| &e.uid == uid && e.recurrence_id == recurrence_id)
            .cloned()
    }

    /// Expanded occurrences for all **visible** collections in `window`.
    #[must_use]
    pub fn occurrences(&self, window: DateWindow, display: Tz) -> Vec<EventOccurrence> {
        let visible: HashSet<&CalendarId> = self
            .collections
            .iter()
            .filter(|c| c.visible)
            .map(|c| &c.id)
            .collect();
        let active: Vec<Arc<CalendarEvent>> = self
            .events
            .iter()
            .filter(|e| visible.contains(&e.calendar_id))
            .cloned()
            .collect();
        EventOccurrence::expand(&active, window, display)
    }

    /// Expanded occurrences across **every** collection regardless of visibility (e.g. reminders).
    #[must_use]
    pub fn all_occurrences(&self, window: DateWindow, display: Tz) -> Vec<EventOccurrence> {
        EventOccurrence::expand(&self.events, window, display)
    }

    /// Filters occurrences by text, calendars, categories, cancelled flag, and optional window.
    /// When `query.window` is `None`, returns one representative occurrence per matching event.
    #[must_use]
    pub fn search(&self, query: &EventQuery, display: Tz) -> Vec<EventOccurrence> {
        let allowed_calendars: HashSet<&CalendarId> = match &query.calendars {
            Some(ids) => ids.iter().collect(),
            None => self
                .collections
                .iter()
                .filter(|c| c.visible)
                .map(|c| &c.id)
                .collect(),
        };
        let scoped: Vec<Arc<CalendarEvent>> = self
            .events
            .iter()
            .filter(|e| allowed_calendars.contains(&e.calendar_id))
            .cloned()
            .collect();

        let candidates = match query.window {
            Some(window) => EventOccurrence::expand(&scoped, window, display),
            None => {
                let mut reps: Vec<EventOccurrence> = scoped
                    .into_iter()
                    .map(|event| EventOccurrence {
                        key: event.recurrence_id.unwrap_or_else(|| event.timing.key()),
                        span: event.timing.in_zone(display),
                        event,
                    })
                    .collect();
                reps.sort_by(|a, b| {
                    (
                        a.span.start_utc(display),
                        &a.event.summary,
                        a.event.uid.as_str(),
                    )
                        .cmp(&(
                            b.span.start_utc(display),
                            &b.event.summary,
                            b.event.uid.as_str(),
                        ))
                });
                reps
            }
        };

        candidates
            .into_iter()
            .filter(|occ| query.matches(occ))
            .collect()
    }

    /// Creates a new event from `draft`.
    ///
    /// # Errors
    ///
    /// Fails if the draft is invalid, the target calendar does not exist or is read-only, or
    /// `uid` already exists.
    pub fn create(
        &mut self,
        draft: EventDraft,
        uid: EventUid,
        now: DateTime<Utc>,
    ) -> Result<ChangeSet, StoreError> {
        draft.validate()?;
        self.ensure_writable(&draft.calendar_id)?;
        if self.events.iter().any(|e| e.uid == uid) {
            return Err(StoreError::DuplicateUid(uid));
        }
        let mut event = CalendarEvent::new(
            uid.clone(),
            draft.calendar_id.clone(),
            draft.summary.trim(),
            draft.timing.clone(),
        );
        draft.apply_fields(&mut event);
        event.recurrence = draft.recurrence(None);
        event.last_modified = Some(now);
        let target = ResourceRef {
            calendar_id: event.calendar_id.clone(),
            uid,
        };
        self.events.push(Arc::new(event));
        Ok(ChangeSet {
            upserts: vec![target],
            removals: Vec::new(),
        })
    }

    /// Edits an event or recurring series according to `scope`.
    ///
    /// # Errors
    ///
    /// Fails if the draft is invalid, the event does not exist, or either the source or target
    /// calendar is unknown or read-only.
    pub fn edit(
        &mut self,
        uid: &EventUid,
        draft: EventDraft,
        scope: EditScope,
        now: DateTime<Utc>,
    ) -> Result<ChangeSet, StoreError> {
        draft.validate()?;
        self.ensure_writable(&draft.calendar_id)?;
        match scope {
            EditScope::Series => self.edit_series(uid, draft, now),
            EditScope::Occurrence(key) => self.edit_occurrence(uid, key, draft, now),
            EditScope::ThisAndFollowing(key) => self.edit_this_and_following(uid, key, draft, now),
        }
    }

    fn edit_series(
        &mut self,
        uid: &EventUid,
        draft: EventDraft,
        now: DateTime<Utc>,
    ) -> Result<ChangeSet, StoreError> {
        let idx = self
            .events
            .iter()
            .position(|e| &e.uid == uid && e.recurrence_id.is_none())
            .ok_or_else(|| StoreError::EventNotFound(uid.clone()))?;
        let old_cal = self.events[idx].calendar_id.clone();
        self.ensure_writable(&old_cal)?;

        let mut updated = (*self.events[idx]).clone();
        draft.apply_fields(&mut updated);
        updated.recurrence = draft.recurrence(updated.recurrence.as_ref());
        updated.sequence = updated.sequence.saturating_add(1);
        updated.last_modified = Some(now);
        updated.raw_ics = None;
        let new_cal = updated.calendar_id.clone();
        self.events[idx] = Arc::new(updated);

        // Overrides share the same `.ics` resource as their master and move with it.
        if new_cal != old_cal {
            for entry in &mut self.events {
                if &entry.uid == uid && entry.recurrence_id.is_some() {
                    let mut moved = (**entry).clone();
                    moved.calendar_id = new_cal.clone();
                    moved.raw_ics = None;
                    *entry = Arc::new(moved);
                }
            }
        }

        let mut changes = ChangeSet {
            upserts: vec![ResourceRef {
                calendar_id: new_cal.clone(),
                uid: uid.clone(),
            }],
            removals: Vec::new(),
        };
        if new_cal != old_cal {
            changes.removals.push(ResourceRef {
                calendar_id: old_cal,
                uid: uid.clone(),
            });
        }
        Ok(changes)
    }

    fn edit_occurrence(
        &mut self,
        uid: &EventUid,
        key: OccurrenceKey,
        draft: EventDraft,
        now: DateTime<Utc>,
    ) -> Result<ChangeSet, StoreError> {
        if let Some(override_idx) = self
            .events
            .iter()
            .position(|e| &e.uid == uid && e.recurrence_id == Some(key))
        {
            let cal = self.events[override_idx].calendar_id.clone();
            self.ensure_writable(&cal)?;
            let mut updated = (*self.events[override_idx]).clone();
            draft.apply_fields(&mut updated);
            // Keep the override in the same collection as its master resource.
            updated.calendar_id = cal.clone();
            updated.recurrence = None;
            updated.sequence = updated.sequence.saturating_add(1);
            updated.last_modified = Some(now);
            updated.raw_ics = None;
            self.events[override_idx] = Arc::new(updated);
            return Ok(ChangeSet {
                upserts: vec![ResourceRef {
                    calendar_id: cal,
                    uid: uid.clone(),
                }],
                removals: Vec::new(),
            });
        }

        let master_idx = self
            .events
            .iter()
            .position(|e| &e.uid == uid && e.recurrence_id.is_none())
            .ok_or_else(|| StoreError::EventNotFound(uid.clone()))?;
        let cal = self.events[master_idx].calendar_id.clone();
        self.ensure_writable(&cal)?;

        if !self.events[master_idx].is_recurring() {
            return self.edit_series(uid, draft, now);
        }

        // Split the single instance out via EXDATE on the master plus a RECURRENCE-ID override.
        let mut master = (*self.events[master_idx]).clone();
        let spec = master
            .recurrence
            .get_or_insert_with(RecurrenceSpec::default);
        if !spec.exdates.contains(&key) {
            spec.exdates.push(key);
        }
        master.last_modified = Some(now);
        master.raw_ics = None;

        let mut override_event = master.clone();
        draft.apply_fields(&mut override_event);
        override_event.calendar_id = cal.clone();
        override_event.recurrence = None;
        override_event.recurrence_id = Some(key);
        override_event.sequence = master.sequence.saturating_add(1);
        override_event.last_modified = Some(now);
        override_event.raw_ics = None;

        self.events[master_idx] = Arc::new(master);
        self.events.push(Arc::new(override_event));
        Ok(ChangeSet {
            upserts: vec![ResourceRef {
                calendar_id: cal,
                uid: uid.clone(),
            }],
            removals: Vec::new(),
        })
    }

    fn edit_this_and_following(
        &mut self,
        uid: &EventUid,
        key: OccurrenceKey,
        draft: EventDraft,
        now: DateTime<Utc>,
    ) -> Result<ChangeSet, StoreError> {
        let master_idx = self
            .events
            .iter()
            .position(|e| &e.uid == uid && e.recurrence_id.is_none())
            .ok_or_else(|| StoreError::EventNotFound(uid.clone()))?;
        let old_cal = self.events[master_idx].calendar_id.clone();
        self.ensure_writable(&old_cal)?;

        if !self.events[master_idx].is_recurring() || key <= self.events[master_idx].timing.key() {
            return self.edit_series(uid, draft, now);
        }

        self.truncate_series_before(master_idx, uid, key, now);
        let new_uid = EventUid::generate();
        let mut changes = self.create(draft, new_uid, now)?;
        changes.upserts.push(ResourceRef {
            calendar_id: old_cal,
            uid: uid.clone(),
        });
        Ok(changes)
    }

    /// Deletes an event, one occurrence (`EXDATE`), or a tail of a recurring series.
    ///
    /// # Errors
    ///
    /// Fails if the event does not exist or belongs to a read-only calendar.
    pub fn delete(
        &mut self,
        uid: &EventUid,
        scope: EditScope,
        now: DateTime<Utc>,
    ) -> Result<ChangeSet, StoreError> {
        let cal = self
            .events
            .iter()
            .find(|e| &e.uid == uid)
            .map(|e| e.calendar_id.clone())
            .ok_or_else(|| StoreError::EventNotFound(uid.clone()))?;
        self.ensure_writable(&cal)?;

        match scope {
            EditScope::Series => {
                self.events.retain(|e| &e.uid != uid);
                Ok(ChangeSet {
                    upserts: Vec::new(),
                    removals: vec![ResourceRef {
                        calendar_id: cal,
                        uid: uid.clone(),
                    }],
                })
            }
            EditScope::Occurrence(key) => {
                self.events
                    .retain(|e| !(&e.uid == uid && e.recurrence_id == Some(key)));
                let Some(master_idx) = self
                    .events
                    .iter()
                    .position(|e| &e.uid == uid && e.recurrence_id.is_none())
                else {
                    let has_remaining = self.events.iter().any(|e| &e.uid == uid);
                    let resource = ResourceRef {
                        calendar_id: cal,
                        uid: uid.clone(),
                    };
                    return Ok(if has_remaining {
                        ChangeSet {
                            upserts: vec![resource],
                            removals: Vec::new(),
                        }
                    } else {
                        ChangeSet {
                            upserts: Vec::new(),
                            removals: vec![resource],
                        }
                    });
                };
                if !self.events[master_idx].is_recurring() {
                    self.events.retain(|e| &e.uid != uid);
                    return Ok(ChangeSet {
                        upserts: Vec::new(),
                        removals: vec![ResourceRef {
                            calendar_id: cal,
                            uid: uid.clone(),
                        }],
                    });
                }
                let mut master = (*self.events[master_idx]).clone();
                let spec = master
                    .recurrence
                    .get_or_insert_with(RecurrenceSpec::default);
                spec.rdates.retain(|d| *d != key);
                if !spec.exdates.contains(&key) {
                    spec.exdates.push(key);
                }
                master.sequence = master.sequence.saturating_add(1);
                master.last_modified = Some(now);
                master.raw_ics = None;
                self.events[master_idx] = Arc::new(master);
                Ok(ChangeSet {
                    upserts: vec![ResourceRef {
                        calendar_id: cal,
                        uid: uid.clone(),
                    }],
                    removals: Vec::new(),
                })
            }
            EditScope::ThisAndFollowing(key) => {
                let Some(master_idx) = self
                    .events
                    .iter()
                    .position(|e| &e.uid == uid && e.recurrence_id.is_none())
                else {
                    return self.delete(uid, EditScope::Series, now);
                };
                if !self.events[master_idx].is_recurring()
                    || key <= self.events[master_idx].timing.key()
                {
                    return self.delete(uid, EditScope::Series, now);
                }
                self.truncate_series_before(master_idx, uid, key, now);
                Ok(ChangeSet {
                    upserts: vec![ResourceRef {
                        calendar_id: cal,
                        uid: uid.clone(),
                    }],
                    removals: Vec::new(),
                })
            }
        }
    }

    fn truncate_series_before(
        &mut self,
        master_idx: usize,
        uid: &EventUid,
        cutoff: OccurrenceKey,
        now: DateTime<Utc>,
    ) {
        let until_str = match cutoff {
            OccurrenceKey::Date(d) => d.pred_opt().unwrap_or(d).format("%Y%m%d").to_string(),
            OccurrenceKey::Floating(dt) => (dt - Duration::seconds(1))
                .format("%Y%m%dT%H%M%S")
                .to_string(),
            OccurrenceKey::Instant(utc) => (utc - Duration::seconds(1))
                .format("%Y%m%dT%H%M%SZ")
                .to_string(),
        };
        let mut master = (*self.events[master_idx]).clone();
        if let Some(spec) = &mut master.recurrence {
            if let Some(rule) = &spec.rule {
                spec.rule = Some(rule.ending_at(&until_str));
            }
            spec.rdates.retain(|d| *d < cutoff);
            spec.exdates.retain(|d| *d < cutoff);
        }
        master.sequence = master.sequence.saturating_add(1);
        master.last_modified = Some(now);
        master.raw_ics = None;
        self.events[master_idx] = Arc::new(master);
        self.events
            .retain(|e| !(&e.uid == uid && e.recurrence_id.is_some_and(|rec_id| rec_id >= cutoff)));
    }

    /// Updates `attendee`'s `PARTSTAT` locally and produces an RFC 5546 `METHOD:REPLY` document.
    ///
    /// # Errors
    ///
    /// Fails if the event does not exist, its calendar is read-only, the event has no organizer,
    /// or `attendee` is not on the attendee list.
    pub fn respond(
        &mut self,
        uid: &EventUid,
        recurrence_id: Option<OccurrenceKey>,
        attendee: &str,
        partstat: PartStat,
        now: DateTime<Utc>,
    ) -> Result<RsvpOutcome, StoreError> {
        if let Some(idx) = self
            .events
            .iter()
            .position(|e| &e.uid == uid && e.recurrence_id == recurrence_id)
        {
            let cal = self.events[idx].calendar_id.clone();
            self.ensure_writable(&cal)?;

            let mut updated = (*self.events[idx]).clone();
            let reply = updated.itip_reply(attendee, partstat, now)?;
            update_attendee_partstat(&mut updated, attendee, partstat, now);
            self.events[idx] = Arc::new(updated);
            return Ok(rsvp_outcome(cal, uid, reply));
        }

        let master_idx = self
            .events
            .iter()
            .position(|e| &e.uid == uid && e.recurrence_id.is_none())
            .ok_or_else(|| StoreError::EventNotFound(uid.clone()))?;
        let cal = self.events[master_idx].calendar_id.clone();
        self.ensure_writable(&cal)?;

        if let Some(occ_key) = recurrence_id
            && self.events[master_idx].is_recurring()
        {
            let mut override_ev = (*self.events[master_idx]).clone();
            override_ev.recurrence_id = Some(occ_key);
            override_ev.recurrence = None;
            if let Some(shifted) = self.events[master_idx].timing.shifted_to(occ_key) {
                override_ev.timing = shifted;
            }
            let reply = override_ev.itip_reply(attendee, partstat, now)?;
            update_attendee_partstat(&mut override_ev, attendee, partstat, now);
            self.events.push(Arc::new(override_ev));
            return Ok(rsvp_outcome(cal, uid, reply));
        }

        let mut updated = (*self.events[master_idx]).clone();
        let reply = updated.itip_reply(attendee, partstat, now)?;
        update_attendee_partstat(&mut updated, attendee, partstat, now);
        self.events[master_idx] = Arc::new(updated);
        Ok(rsvp_outcome(cal, uid, reply))
    }

    /// Imports every `VEVENT` from `doc` into `target_calendar`, replacing matching `(uid, recurrence_id)` entries.
    ///
    /// # Errors
    ///
    /// Fails if `target_calendar` does not exist or is read-only.
    pub fn import(
        &mut self,
        doc: IcsDocument,
        target_calendar: &CalendarId,
    ) -> Result<ChangeSet, StoreError> {
        self.ensure_writable(target_calendar)?;
        let mut changes = ChangeSet::default();
        for mut event in doc.events {
            event.calendar_id = target_calendar.clone();
            if event.itip_method.is_none() {
                event.itip_method = doc.method;
            }
            let resource = ResourceRef {
                calendar_id: target_calendar.clone(),
                uid: event.uid.clone(),
            };
            if let Some(existing) = self.events.iter_mut().find(|e| {
                e.calendar_id == *target_calendar
                    && e.uid == event.uid
                    && e.recurrence_id == event.recurrence_id
            }) {
                *existing = Arc::new(event);
            } else {
                self.events.push(Arc::new(event));
            }
            if !changes.upserts.contains(&resource) {
                changes.upserts.push(resource);
            }
        }
        Ok(changes)
    }

    /// Exports one resource (`uid` master plus all `RECURRENCE-ID` overrides) as an [`IcsDocument`].
    #[must_use]
    pub fn export_resource(&self, uid: &EventUid) -> Option<IcsDocument> {
        let mut events: Vec<CalendarEvent> = self
            .events
            .iter()
            .filter(|e| &e.uid == uid)
            .map(|e| (**e).clone())
            .collect();
        if events.is_empty() {
            return None;
        }
        events.sort_by_key(|e| e.recurrence_id);
        let method = events.iter().find_map(|e| e.itip_method);
        Some(IcsDocument::new(method, events))
    }

    /// Exports all events of `calendar_id` along with its display name and color.
    #[must_use]
    pub fn export_collection(&self, calendar_id: &CalendarId) -> IcsDocument {
        let meta = self.collection(calendar_id);
        let events: Vec<CalendarEvent> = self
            .events
            .iter()
            .filter(|e| &e.calendar_id == calendar_id)
            .map(|e| (**e).clone())
            .collect();
        IcsDocument {
            method: Some(ItipMethod::Publish),
            name: meta.map(|c| c.display_name.clone()),
            color: meta.map(|c| c.color.hex),
            events,
            warnings: Vec::new(),
        }
    }

    fn ensure_writable(&self, id: &CalendarId) -> Result<(), StoreError> {
        let Some(collection) = self.collection(id) else {
            return Err(StoreError::UnknownCalendar(id.clone()));
        };
        if collection.read_only {
            return Err(StoreError::ReadOnlyCalendar(id.clone()));
        }
        Ok(())
    }
}

fn update_attendee_partstat(
    event: &mut CalendarEvent,
    attendee: &str,
    partstat: PartStat,
    now: DateTime<Utc>,
) {
    for participant in &mut event.attendees {
        if participant.is(attendee) {
            participant.partstat = partstat;
            participant.rsvp = false;
        }
    }
    event.last_modified = Some(now);
    event.raw_ics = None;
}

fn rsvp_outcome(calendar_id: CalendarId, uid: &EventUid, reply: IcsDocument) -> RsvpOutcome {
    RsvpOutcome {
        changes: ChangeSet {
            upserts: vec![ResourceRef {
                calendar_id,
                uid: uid.clone(),
            }],
            removals: Vec::new(),
        },
        reply,
    }
}
