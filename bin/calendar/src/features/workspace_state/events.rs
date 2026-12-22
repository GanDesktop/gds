//! Event CRUD, recurrence-aware editing/rescheduling, quick-add, RSVP, and export actions.

use chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime};
use chrono_tz::Tz;
use gds::ui::notifications;
use zgui::prelude::*;

use super::{
    CalendarController, ContextMenuState, ContextMenuTarget, DeletePrompt, EditorMode,
    EditorRequest, PendingReschedule, RescheduleOp, SelectedEvent,
};
use crate::{
    entities::{
        AlarmTrigger, CalendarId, DragScopeChoice, EditScope, EventDraft, EventOccurrence,
        EventTiming, EventUid, OccurrenceSpan, PartStat, QuickAddContext, QuickAddPreview,
        StoreError, plan_drag_move, plan_duration_resize,
    },
    shared::time::{format_all_day_summary, format_timed_summary},
};

impl CalendarController {
    pub fn open_go_to_date(self) {
        gds::app::ui::dismiss_transients();
        self.go_to_date_gen.update(|g| *g = g.wrapping_add(1));
        self.go_to_date_open.set(true);
    }

    pub fn open_event_context_menu(self, occ: EventOccurrence, position: (f32, f32)) {
        self.quick_peek.set(None);
        self.select_occurrence(&occ, false);
        self.context_menu.set(Some(ContextMenuState {
            target: ContextMenuTarget::Event(occ),
            position,
        }));
        self.context_menu_gen.update(|g| *g = g.wrapping_add(1));
    }

    pub fn open_cell_context_menu(self, date: NaiveDate, hour: Option<u32>, position: (f32, f32)) {
        self.quick_peek.set(None);
        self.selected_date.set(date);
        self.context_menu.set(Some(ContextMenuState {
            target: ContextMenuTarget::Cell { date, hour },
            position,
        }));
        self.context_menu_gen.update(|g| *g = g.wrapping_add(1));
    }

    pub fn open_quick_peek_at(self, anchor: Option<(f32, f32)>) {
        if self.selected_occurrence_untracked().is_none() {
            return;
        }
        self.context_menu.set(None);
        let pos = anchor.unwrap_or((540.0, 260.0));
        self.quick_peek.set(Some(pos));
    }

    pub fn toggle_quick_peek(self) {
        if self.quick_peek.get_untracked().is_some() {
            self.quick_peek.set(None);
        } else {
            self.open_quick_peek_at(None);
        }
    }

    pub fn move_event_to_calendar(self, uid: &EventUid, target: CalendarId) {
        if self
            .collection_for_untracked(&target)
            .is_some_and(|c| c.read_only)
        {
            notifications::warning("Target calendar is read-only.");
            return;
        }
        let existing = self
            .store
            .with_value(|store| store.borrow().find(uid, None));
        let Some(ev) = existing else {
            return;
        };
        if ev.calendar_id == target {
            return;
        }
        let mut draft = EventDraft::from_event(&ev);
        draft.calendar_id = target.clone();
        let title = draft.summary.clone();
        let now = self.now_utc();
        let mut persist_err = None;
        let outcome = self.store.with_value(|store| {
            let mut guard = store.borrow_mut();
            let changes = guard.edit(uid, draft, EditScope::Series, now)?;
            persist_err = self.persist_changes(&guard, &changes);
            Ok::<(), StoreError>(())
        });
        match outcome {
            Ok(()) => {
                if let Some(err) = persist_err {
                    notifications::error(err);
                }
                self.store_version.update(|v| *v += 1);
                let cal_name = self
                    .collection_for_untracked(&target)
                    .map(|c| c.display_name)
                    .unwrap_or_else(|| target.to_string());
                let msg = format!("Moved \"{title}\" to {cal_name}");
                self.status_text.set(msg.clone());
                notifications::success(msg);
            }
            Err(err) => notifications::error(err.to_string()),
        }
    }

    /// Commits a timeline pointer drag-move or bottom-edge resize. Non-recurring events persist
    /// immediately; recurring events prompt the user to pick Single Occurrence vs Entire Series.
    pub fn apply_timeline_reschedule(self, occurrence: EventOccurrence, op: RescheduleOp) {
        if self
            .collection_for_untracked(&occurrence.event.calendar_id)
            .is_some_and(|c| c.read_only)
        {
            notifications::warning("This calendar is read-only.");
            return;
        }
        let prefs = self.prefs.snapshot();
        let zone = prefs.display_zone();
        let planned = match op {
            RescheduleOp::Move(target) => {
                plan_drag_move(&occurrence, target, zone, DragScopeChoice::SingleOccurrence)
            }
            RescheduleOp::Resize(target) => {
                plan_duration_resize(&occurrence, target, zone, DragScopeChoice::SingleOccurrence)
            }
        };
        if planned.preview_span == occurrence.span {
            return;
        }
        if occurrence.is_recurring() {
            gds::app::ui::dismiss_transients();
            let preview_label = format_span_summary(&planned.preview_span, prefs.use_24h);
            self.reschedule_prompt.set(Some(PendingReschedule {
                occurrence,
                op,
                preview_label,
            }));
            self.reschedule_gen.update(|g| *g = g.wrapping_add(1));
            self.reschedule_open.set(true);
            return;
        }
        self.execute_reschedule(
            &occurrence.event.uid,
            planned.draft,
            planned.scope,
            planned.preview_span.first_day(),
        );
    }

    pub fn commit_pending_reschedule(self, choice: DragScopeChoice) {
        let Some(pending) = self.reschedule_prompt.get_untracked() else {
            return;
        };
        let zone = self.prefs.snapshot().display_zone();
        let planned = match pending.op {
            RescheduleOp::Move(target) => plan_drag_move(&pending.occurrence, target, zone, choice),
            RescheduleOp::Resize(target) => {
                plan_duration_resize(&pending.occurrence, target, zone, choice)
            }
        };
        self.execute_reschedule(
            &pending.occurrence.event.uid,
            planned.draft,
            planned.scope,
            planned.preview_span.first_day(),
        );
    }

    fn execute_reschedule(
        self,
        uid: &EventUid,
        draft: EventDraft,
        scope: EditScope,
        target_day: NaiveDate,
    ) {
        let title = draft.summary.clone();
        let key = draft.timing.key();
        let now = self.now_utc();
        let mut persist_err = None;
        let outcome = self.store.with_value(|store| {
            let mut guard = store.borrow_mut();
            let changes = guard.edit(uid, draft, scope, now)?;
            persist_err = self.persist_changes(&guard, &changes);
            Ok::<(), StoreError>(())
        });
        match outcome {
            Ok(()) => {
                if let Some(err) = persist_err {
                    notifications::error(err);
                }
                self.store_version.update(|v| *v += 1);
                self.selected_date.set(target_day);
                self.selected.set(Some(SelectedEvent {
                    uid: uid.clone(),
                    key,
                }));
                let msg = format!("Rescheduled \"{title}\"");
                self.status_text.set(msg.clone());
                notifications::success(msg);
            }
            Err(err) => notifications::error(err.to_string()),
        }
    }

    pub fn preview_quick_add(self, input: &str) -> Option<QuickAddPreview> {
        self.store_version.track();
        let zone = self.display_zone();
        let now = self.now_local();
        let default_cal = self.default_writable_calendar();
        self.store.with_value(|store| {
            let guard = store.borrow();
            let ctx = QuickAddContext {
                now,
                zone,
                calendars: guard.collections(),
                default_calendar: default_cal,
                default_duration: Duration::minutes(60),
            };
            QuickAddPreview::parse(input, &ctx).ok()
        })
    }

    pub fn commit_quick_add(self) -> bool {
        let input = self.quick_add_text.get_untracked();
        let zone = self.prefs.snapshot().display_zone();
        let now_local = self.now_local_untracked();
        let default_cal = self.default_writable_calendar();
        let preview = self.store.with_value(|store| {
            let guard = store.borrow();
            let ctx = QuickAddContext {
                now: now_local,
                zone,
                calendars: guard.collections(),
                default_calendar: default_cal,
                default_duration: Duration::minutes(60),
            };
            QuickAddPreview::parse(&input, &ctx).ok()
        });
        let Some(preview) = preview else {
            return false;
        };
        let title = preview.title.clone();
        let mut draft = preview.into_draft();
        if draft.alarms.is_empty()
            && let Some(mins) = self.prefs.snapshot().default_reminder_min
        {
            draft.alarms.push(AlarmTrigger::before_start(mins));
        }
        let target_day = draft
            .timing
            .in_zone(self.prefs.snapshot().display_zone())
            .first_day();
        let uid = EventUid::generate();
        let key = draft.timing.key();
        let now = self.now_utc();
        let mut persist_err = None;
        let outcome = self.store.with_value(|store| {
            let mut guard = store.borrow_mut();
            let changes = guard.create(draft, uid.clone(), now)?;
            persist_err = self.persist_changes(&guard, &changes);
            Ok::<(), StoreError>(())
        });
        match outcome {
            Ok(()) => {
                if let Some(err) = persist_err {
                    notifications::error(err);
                }
                self.store_version.update(|v| *v += 1);
                self.quick_add_text.set(String::new());
                self.quick_add_open.set(false);
                self.select_date(target_day);
                self.selected.set(Some(SelectedEvent { uid, key }));
                self.status_text.set(format!("Added \"{title}\""));
                notifications::success(format!("Added \"{title}\""));
                true
            }
            Err(error) => {
                notifications::error(error.to_string());
                false
            }
        }
    }

    pub fn create_event_from_timing(self, summary: String, timing: EventTiming) -> bool {
        let title = summary.trim();
        if title.is_empty() {
            return false;
        }
        let prefs = self.prefs.snapshot();
        let mut draft = EventDraft::new(self.default_writable_calendar(), timing);
        draft.summary = title.to_owned();
        if let Some(mins) = prefs.default_reminder_min {
            draft.alarms.push(AlarmTrigger::before_start(mins));
        }
        let target_day = draft.timing.in_zone(prefs.display_zone()).first_day();
        let uid = EventUid::generate();
        let key = draft.timing.key();
        let now = self.now_utc();
        let mut persist_err = None;
        let outcome = self.store.with_value(|store| {
            let mut guard = store.borrow_mut();
            let changes = guard.create(draft, uid.clone(), now)?;
            persist_err = self.persist_changes(&guard, &changes);
            Ok::<(), StoreError>(())
        });
        match outcome {
            Ok(()) => {
                if let Some(err) = persist_err {
                    notifications::error(err);
                }
                self.store_version.update(|v| *v += 1);
                self.select_date(target_day);
                self.selected.set(Some(SelectedEvent { uid, key }));
                let msg = format!("Added \"{title}\"");
                self.status_text.set(msg.clone());
                notifications::success(msg);
                true
            }
            Err(error) => {
                notifications::error(error.to_string());
                false
            }
        }
    }

    pub fn open_create_with_timing(self, summary: String, timing: EventTiming) {
        gds::app::ui::dismiss_transients();
        let prefs = self.prefs.snapshot();
        let mut draft = EventDraft::new(self.default_writable_calendar(), timing);
        draft.summary = summary.trim().to_owned();
        if let Some(mins) = prefs.default_reminder_min {
            draft.alarms.push(AlarmTrigger::before_start(mins));
        }
        self.editor_request.set(Some(EditorRequest {
            mode: EditorMode::Create,
            draft,
            scope: EditScope::Series,
        }));
        self.editor_gen.update(|g| *g = g.wrapping_add(1));
        self.editor_open.set(true);
    }

    pub fn open_create_event(self) {
        let date = self.selected_date.get_untracked();
        self.open_create_at(date, 10);
    }

    pub fn open_create_at(self, date: NaiveDate, hour: u32) {
        gds::app::ui::dismiss_transients();
        let prefs = self.prefs.snapshot();
        let zone = prefs.display_zone();
        let mut draft = EventDraft::new(
            self.default_writable_calendar(),
            default_event_timing(date, hour, zone),
        );
        if let Some(mins) = prefs.default_reminder_min {
            draft.alarms.push(AlarmTrigger::before_start(mins));
        }
        self.editor_request.set(Some(EditorRequest {
            mode: EditorMode::Create,
            draft,
            scope: EditScope::Series,
        }));
        self.editor_gen.update(|g| *g = g.wrapping_add(1));
        self.editor_open.set(true);
    }

    pub fn open_edit_selected(self) {
        gds::app::ui::dismiss_transients();
        let Some(occ) = self.selected_occurrence_untracked() else {
            return;
        };
        if self
            .collection_for_untracked(&occ.event.calendar_id)
            .is_some_and(|c| c.read_only)
        {
            notifications::warning("This calendar is read-only.");
            return;
        }
        let draft = EventDraft::from_event(&occ.event);
        let recurring = occ.event.is_recurring();
        self.editor_request.set(Some(EditorRequest {
            mode: EditorMode::Edit {
                uid: occ.event.uid.clone(),
                occurrence: occ.key,
                recurring,
            },
            draft,
            scope: if recurring {
                EditScope::Occurrence(occ.key)
            } else {
                EditScope::Series
            },
        }));
        self.editor_gen.update(|g| *g = g.wrapping_add(1));
        self.editor_open.set(true);
    }

    pub fn save_editor(
        self,
        mode: EditorMode,
        draft: EventDraft,
        scope: EditScope,
    ) -> Result<(), String> {
        let title = draft.summary.clone();
        let key = draft.timing.key();
        let day = draft
            .timing
            .in_zone(self.prefs.snapshot().display_zone())
            .first_day();
        let now = self.now_utc();
        let mut persist_err = None;
        let saved_uid = match mode {
            EditorMode::Create => {
                let uid = EventUid::generate();
                let res = self.store.with_value(|store| {
                    let mut guard = store.borrow_mut();
                    let changes = guard.create(draft, uid.clone(), now)?;
                    persist_err = self.persist_changes(&guard, &changes);
                    Ok::<(), StoreError>(())
                });
                res.map_err(|e| e.to_string())?;
                uid
            }
            EditorMode::Edit { uid, .. } => {
                let res = self.store.with_value(|store| {
                    let mut guard = store.borrow_mut();
                    let changes = guard.edit(&uid, draft, scope, now)?;
                    persist_err = self.persist_changes(&guard, &changes);
                    Ok::<(), StoreError>(())
                });
                res.map_err(|e| e.to_string())?;
                uid
            }
        };
        if let Some(err) = persist_err {
            notifications::error(err);
        }
        self.store_version.update(|v| *v += 1);
        self.select_date(day);
        self.selected.set(Some(SelectedEvent {
            uid: saved_uid,
            key,
        }));
        self.status_text.set(format!("Saved \"{title}\""));
        notifications::success(format!("Saved \"{title}\""));
        Ok(())
    }

    pub fn request_delete_selected(self) {
        gds::app::ui::dismiss_transients();
        let Some(occ) = self.selected_occurrence_untracked() else {
            return;
        };
        if self
            .collection_for_untracked(&occ.event.calendar_id)
            .is_some_and(|c| c.read_only)
        {
            notifications::warning("This calendar is read-only.");
            return;
        }
        self.delete_prompt.set(Some(DeletePrompt {
            uid: occ.event.uid.clone(),
            occurrence: occ.key,
            summary: occ.event.summary.clone(),
            recurring: occ.event.is_recurring(),
        }));
        self.delete_gen.update(|g| *g = g.wrapping_add(1));
        self.delete_open.set(true);
    }

    pub fn confirm_delete(self, scope: EditScope) {
        let Some(prompt) = self.delete_prompt.get_untracked() else {
            return;
        };
        let now = self.now_utc();
        let mut persist_err = None;
        let res = self.store.with_value(|store| {
            let mut guard = store.borrow_mut();
            let changes = guard.delete(&prompt.uid, scope, now)?;
            persist_err = self.persist_changes(&guard, &changes);
            Ok::<(), StoreError>(())
        });
        match res {
            Ok(()) => {
                if let Some(err) = persist_err {
                    notifications::error(err);
                }
                self.store_version.update(|v| *v += 1);
                self.selected.set(None);
                self.status_text
                    .set(format!("Deleted \"{}\"", prompt.summary));
                notifications::info(format!("Deleted \"{}\"", prompt.summary));
            }
            Err(error) => notifications::error(error.to_string()),
        }
    }

    pub fn duplicate_selected(self) {
        let Some(occ) = self.selected_occurrence_untracked() else {
            return;
        };
        let mut draft = EventDraft::from_event(&occ.event);
        draft.summary = format!("{} (Copy)", draft.summary);
        draft.timing = shift_timing_days(&draft.timing, 1);
        if self
            .collection_for_untracked(&draft.calendar_id)
            .is_some_and(|c| c.read_only)
        {
            draft.calendar_id = self.default_writable_calendar();
        }
        let _ = self.save_editor(EditorMode::Create, draft, EditScope::Series);
    }

    pub fn respond_selected(self, status: PartStat) {
        self.respond_selected_with_scope(status, false);
    }

    pub fn export_selected_ics(self) {
        let Some(occ) = self.selected_occurrence_untracked() else {
            return;
        };
        let exported = self
            .store
            .with_value(|store| store.borrow().export_resource(&occ.event.uid));
        let Some(doc) = exported else {
            return;
        };
        let file_name = format!("{}.ics", CalendarId::slugify(&occ.event.summary));
        self.export_ics_via_portal(
            "Export Calendar (.ics)",
            file_name,
            doc.to_ics(),
            "Exported",
        );
    }

    pub fn export_collection_ics(self, id: &CalendarId) {
        let doc = self
            .store
            .with_value(|store| store.borrow().export_collection(id));
        let file_name = format!("gds-calendar-{}.ics", id.as_str());
        self.export_ics_via_portal(
            "Export Calendar (.ics)",
            file_name,
            doc.to_ics(),
            "Exported collection to",
        );
    }
}

fn format_span_summary(span: &OccurrenceSpan, use_24h: bool) -> String {
    match span {
        OccurrenceSpan::AllDay {
            start,
            end_exclusive,
        } => format_all_day_summary(*start, *end_exclusive),
        OccurrenceSpan::Timed { start, end } => {
            format_timed_summary(start.naive_local(), end.naive_local(), use_24h)
        }
    }
}

pub(super) fn shift_timing_days(timing: &EventTiming, days: i64) -> EventTiming {
    let delta = Duration::days(days);
    match timing {
        EventTiming::AllDay {
            start,
            end_exclusive,
        } => EventTiming::AllDay {
            start: *start + delta,
            end_exclusive: *end_exclusive + delta,
        },
        EventTiming::Floating { start, end } => EventTiming::Floating {
            start: *start + delta,
            end: *end + delta,
        },
        EventTiming::Zoned { start, end, tzid } => EventTiming::Zoned {
            start: *start + delta,
            end: *end + delta,
            tzid: tzid.clone(),
        },
    }
}

fn default_event_timing(date: NaiveDate, hour: u32, zone: Tz) -> EventTiming {
    let start_t = NaiveTime::from_hms_opt(hour.min(23), 0, 0).unwrap_or(NaiveTime::MIN);
    let start_dt = NaiveDateTime::new(date, start_t);
    let end_dt = start_dt + Duration::hours(1);
    EventTiming::zoned(zone, start_dt, end_dt)
}
