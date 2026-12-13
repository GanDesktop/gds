//! Event CRUD, recurrence-aware editing/rescheduling, quick-add, clipboard, RSVP, and export actions.

use chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime};
use chrono_tz::Tz;
use gds::{app::Gds, i18n::Language, ui::notifications};
use zgui::{
    platform::{ClipboardKind, ClipboardMime},
    prelude::*,
};

use super::{
    CalendarController, ContextMenuState, ContextMenuTarget, DeletePrompt, EditorMode,
    EditorRequest, MAX_CLIPBOARD_BYTES, PendingReschedule, RescheduleOp, SelectedEvent, storage,
};
use crate::{
    entities::{
        AlarmTrigger, CalendarId, ClipboardImport, ClipboardLocale, ClipboardOffer,
        DragScopeChoice, EditScope, EventDraft, EventOccurrence, EventTiming, EventUid, ItipMethod,
        MIME_ICAL, MIME_ICAL_UTF8, MIME_TEXT_UTF8, MIME_URI_LIST, OccurrenceSpan, PartStat,
        QuickAddContext, QuickAddPreview, StoreError, plan_drag_move, plan_duration_resize,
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
                self.inspector_modal_open.set(false);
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

    /// Publishes the selected event as a multi-MIME Wayland clipboard offer (`text/calendar`,
    /// `text/uri-list`, localized `text/plain`) plus an in-process fallback cache.
    pub fn copy_selected(self) {
        let Some(occ) = self.selected_occurrence_untracked() else {
            return;
        };
        let draft = EventDraft::from_event(&occ.event);
        let summary = draft.summary.clone();
        self.copied_event.set(Some(draft));

        let zone = self.prefs.snapshot().display_zone();
        let locale =
            if Gds::try_current().is_some_and(|gds| gds.i18n().language() == Language::Chinese) {
                ClipboardLocale::ZhCn
            } else {
                ClipboardLocale::En
            };
        let source_path = self
            .vdir_root_path()
            .join(occ.event.calendar_id.as_str())
            .join(format!(
                "{}.ics",
                occ.event.uid.as_str().replace(['/', '\\'], "_")
            ));
        let source_opt = source_path.is_file().then_some(source_path.as_path());
        let offer = ClipboardOffer::from_event(&occ.event, zone, locale, source_opt);

        if !self.headless
            && let Some(clip) = try_use_clipboard()
        {
            let entries: Vec<ClipboardMime> = offer
                .entries
                .into_iter()
                .map(|e| ClipboardMime::new(e.mime, e.bytes))
                .collect();
            zgui::reactive::spawn_local(async move {
                let _ = clip
                    .write_mime(ClipboardKind::Standard, entries, None)
                    .await;
            });
        }

        self.status_text.set(format!("Copied \"{summary}\""));
        notifications::info(format!("Copied \"{summary}\""));
    }

    /// Pastes a calendar event, raw `VCALENDAR`, `.ics` file URI, or `webcal://` URL from the
    /// multi-MIME Wayland clipboard onto the selected date (falling back to the in-process copy).
    pub fn paste_copied(self) {
        if !self.headless
            && let Some(clip) = try_use_clipboard()
        {
            let target_cal = self.default_writable_calendar();
            let requested = vec![
                MIME_ICAL_UTF8.to_owned(),
                MIME_ICAL.to_owned(),
                MIME_URI_LIST.to_owned(),
                MIME_TEXT_UTF8.to_owned(),
                "text/plain".to_owned(),
            ];
            zgui::reactive::spawn_local(async move {
                let offer = clip
                    .read_mime(ClipboardKind::Standard, requested, MAX_CLIPBOARD_BYTES)
                    .await
                    .ok()
                    .flatten();
                let parsed = offer.and_then(|o| {
                    for entry in &o.entries {
                        if let Ok(import) =
                            ClipboardImport::parse(&entry.mime_type, &entry.bytes, &target_cal)
                        {
                            return Some(import);
                        }
                    }
                    None
                });
                match parsed {
                    Some(import) => self.apply_clipboard_import(import),
                    None => self.paste_in_process_copied(),
                }
            });
            return;
        }
        self.paste_in_process_copied();
    }

    pub fn apply_clipboard_import(self, import: ClipboardImport) {
        match import {
            ClipboardImport::IcsDocument(doc) => {
                if doc.events.len() == 1 && doc.method != Some(ItipMethod::Request) {
                    if let Some(ev) = doc.events.into_iter().next() {
                        let mut draft = EventDraft::from_event(&ev);
                        self.shift_and_paste_draft(&mut draft);
                    }
                } else if !doc.events.is_empty() {
                    self.open_ics_document("clipboard.ics".to_owned(), doc);
                }
            }
            ClipboardImport::FilePaths(paths) => {
                if let Some(first) = paths.first() {
                    self.open_ics_path(first);
                }
            }
            ClipboardImport::WebcalUris(uris) => {
                if let Some(first) = uris.first() {
                    let msg = format!("Detected webcal feed URI: {first}");
                    self.status_text.set(msg.clone());
                    notifications::info(msg);
                }
            }
            ClipboardImport::Mixed { files, webcal_uris } => {
                if let Some(first) = files.first() {
                    self.open_ics_path(first);
                } else if let Some(uri) = webcal_uris.first() {
                    notifications::info(format!("Detected webcal feed URI: {uri}"));
                }
            }
        }
    }

    fn paste_in_process_copied(self) {
        let Some(mut draft) = self.copied_event.get_untracked() else {
            return;
        };
        self.shift_and_paste_draft(&mut draft);
    }

    fn shift_and_paste_draft(self, draft: &mut EventDraft) {
        let target_day = self.selected_date.get_untracked();
        let current_day = draft
            .timing
            .in_zone(self.prefs.snapshot().display_zone())
            .first_day();
        let delta = (target_day - current_day).num_days();
        draft.timing = shift_timing_days(&draft.timing, delta);
        if self
            .collection_for_untracked(&draft.calendar_id)
            .is_some_and(|c| c.read_only)
        {
            draft.calendar_id = self.default_writable_calendar();
        }
        let _ = self.save_editor(EditorMode::Create, draft.clone(), EditScope::Series);
    }

    pub fn respond_selected(self, status: PartStat) {
        let Some(occ) = self.selected_occurrence_untracked() else {
            return;
        };
        let email = self.prefs.snapshot().user_email;
        let now = self.now_utc();
        let mut persist_err = None;
        let outcome = self.store.with_value(|store| {
            let mut guard = store.borrow_mut();
            let rsvp =
                guard.respond(&occ.event.uid, occ.event.recurrence_id, &email, status, now)?;
            persist_err = self.persist_changes(&guard, &rsvp.changes);
            Ok::<String, StoreError>(rsvp.reply.to_ics())
        });
        match outcome {
            Ok(reply_ics) => {
                if let Some(err) = persist_err {
                    notifications::error(err);
                }
                self.last_reply_ics.set(Some(reply_ics));
                self.store_version.update(|v| *v += 1);
                let verb = match status {
                    PartStat::Accepted => "Accepted",
                    PartStat::Tentative => "Marked tentative",
                    PartStat::Declined => "Declined",
                    PartStat::NeedsAction => "Reset RSVP for",
                };
                let msg = format!("{verb} \"{}\" (iTIP REPLY ready)", occ.event.summary);
                self.status_text.set(msg.clone());
                notifications::success(msg);
            }
            Err(error) => notifications::error(error.to_string()),
        }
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
        let ics = doc.to_ics();
        let file_name = format!("{}.ics", CalendarId::slugify(&occ.event.summary));
        match storage::export_ics_to_temp(&file_name, &ics) {
            Ok(dest) => {
                let msg = format!("Exported {}", dest.display());
                self.status_text.set(msg.clone());
                notifications::success(msg);
            }
            Err(error) => notifications::error(format!("Export failed: {error}")),
        }
    }

    pub fn export_collection_ics(self, id: &CalendarId) {
        let doc = self
            .store
            .with_value(|store| store.borrow().export_collection(id));
        let file_name = format!("gds-calendar-{}.ics", id.as_str());
        match storage::export_ics_to_temp(&file_name, &doc.to_ics()) {
            Ok(dest) => {
                let msg = format!("Exported collection to {}", dest.display());
                self.status_text.set(msg.clone());
                notifications::success(msg);
            }
            Err(error) => notifications::error(format!("Export failed: {error}")),
        }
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

fn shift_timing_days(timing: &EventTiming, days: i64) -> EventTiming {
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
