//! CalDAV sync triggers, VTODO tasks, calendar import/creation, D-Bus activation, and reminders.

use std::path::{Path, PathBuf};

use chrono::{Duration, NaiveDate, NaiveTime, Timelike as _};
use chrono_tz::Tz;
use gds::{
    app::Gds,
    service::desktop::{
        DesktopNotification, NotificationActionEvent, NotificationUrgency, notify_background,
    },
    ui::notifications,
};
use zgui::prelude::*;

use super::{
    CalendarController, CalendarView, EditScope, EditorMode, ImportPreview, RightPaneTab,
    SelectedEvent, date_in_same_period, storage,
};
use crate::entities::{
    CalendarCollection, CalendarColor, CalendarId, ConflictResolution, DateWindow, EventDraft,
    EventTiming, EventUid, FreeSlot, IcsDocument, OccurrenceKey, PaletteRole, ReminderKey,
    ReminderPlan, ReminderStateStore, Rgb, SourceKind, StoreError, SyncConflict, TodoDue, TodoItem,
    TodoRepository, TodoStatus, WorkHours, decode_open_event_target, decode_reminder_action_target,
    default_reminder_state_path, suggest_free_slots,
};

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use crate::entities::{DesktopAction, DesktopActivation, SystemClockEvent};

impl CalendarController {
    pub fn start_caldav_sync(self) {
        let (cols, _) = self.snapshot_collections_and_events();
        let vdir_root = self.vdir_root_path();
        let store_snapshot = self.snapshot_store();
        self.caldav
            .start_and_sync(cols, vdir_root, store_snapshot, move |next, summary| {
                self.replace_store(next);
                self.status_text.set(summary);
            });
    }

    pub fn simulate_caldav_push(self) {
        let (cols, _) = self.snapshot_collections_and_events();
        let vdir_root = self.vdir_root_path();
        let store_snapshot = self.snapshot_store();
        self.caldav.simulate_remote_push_and_sync(
            cols,
            vdir_root,
            store_snapshot,
            move |next, summary| {
                self.replace_store(next);
                self.status_text.set(summary);
            },
        );
    }

    pub fn simulate_caldav_conflict(self) {
        let (cols, _) = self.snapshot_collections_and_events();
        let vdir_root = self.vdir_root_path();
        let store_snapshot = self.snapshot_store();
        let now = self.now_utc();
        self.caldav.simulate_etag_conflict(
            cols,
            vdir_root,
            store_snapshot,
            now,
            move |next, summary| {
                self.replace_store(next);
                self.status_text.set(summary);
            },
        );
    }

    pub fn resolve_caldav_conflict(self, conflict: SyncConflict, resolution: ConflictResolution) {
        let vdir_root = self.vdir_root_path();
        let store_snapshot = self.snapshot_store();
        self.caldav.resolve_conflict(
            conflict,
            resolution,
            vdir_root,
            store_snapshot,
            move |next, summary| {
                self.replace_store(next);
                self.status_text.set(summary);
            },
        );
    }

    pub fn reload_from_vdir(self) {
        let root = self.vdir_root_path();
        let reloaded = self.repo.with_value(|repo| repo.borrow().load().ok());
        if let Some(loaded) = reloaded
            && !loaded.store.collections().is_empty()
        {
            self.store
                .with_value(|store| *store.borrow_mut() = loaded.store);
            self.store_version.update(|v| *v += 1);
        }
        if let Ok(list) = TodoRepository::load_from_vdir(&root) {
            self.todos.set(list);
        }
    }

    pub fn open_todo_count(self) -> usize {
        self.todos.with(|list| {
            list.iter()
                .filter(|t| !matches!(t.status, TodoStatus::Completed | TodoStatus::Cancelled))
                .count()
        })
    }

    pub fn toggle_todo(self, uid: &EventUid) {
        let now = self.now_utc();
        let root = self.vdir_root_path();
        let mut list = self.todos.get_untracked();
        if let Some(item) = list.iter_mut().find(|t| &t.uid == uid) {
            let completed = item.status != TodoStatus::Completed;
            item.set_completed(completed, now);
            let save_err = TodoRepository::save_to_vdir(&root, item).err();
            let summary = item.summary.clone();
            self.todos.set(list);
            if let Some(err) = save_err {
                notifications::error(format!("Could not save task \"{summary}\": {err}"));
            }
            self.status_text.set(if completed {
                format!("Completed task \"{summary}\"")
            } else {
                format!("Reopened task \"{summary}\"")
            });
        }
    }

    pub fn set_right_pane_tab(self, tab: RightPaneTab) {
        self.right_pane_tab.set(tab);
        self.tasks_dock_open
            .set(tab == RightPaneTab::Tasks && self.prefs.snapshot().inspector_open);
        self.prefs.edit(|p| {
            p.right_pane_tab = tab;
            p.tasks_dock_open = false;
        });
    }

    pub fn open_right_pane(self, tab: RightPaneTab) {
        self.right_pane_tab.set(tab);
        self.tasks_dock_open.set(tab == RightPaneTab::Tasks);
        self.prefs.edit(|p| {
            p.inspector_open = true;
            p.right_pane_tab = tab;
            p.tasks_dock_open = false;
        });
    }

    pub fn close_right_pane(self) {
        self.tasks_dock_open.set(false);
        self.prefs.edit(|p| {
            p.inspector_open = false;
            p.tasks_dock_open = false;
        });
    }

    pub fn is_right_pane_open(self) -> bool {
        self.prefs.signal().with(|p| p.inspector_open) || self.tasks_dock_open.get()
    }

    pub fn is_details_pane_active_untracked(self) -> bool {
        let prefs = self.prefs.snapshot();
        !prefs.low_noise_mode
            && prefs.inspector_open
            && self.right_pane_tab.get_untracked() == RightPaneTab::Details
            && !self.tasks_dock_open.get_untracked()
    }

    pub fn is_anchor_in_current_period(self) -> bool {
        date_in_same_period(
            self.anchor_date.get(),
            self.today(),
            self.view.get(),
            self.week_start(),
        )
    }

    pub fn create_todo(self, summary: String, priority: u8, due: Option<NaiveDate>) {
        let cal = self.default_writable_calendar();
        self.create_todo_full(
            summary,
            cal,
            priority,
            due.map(TodoDue::Date),
            String::new(),
            0,
        );
    }

    pub fn create_todo_full(
        self,
        summary: String,
        calendar_id: CalendarId,
        priority: u8,
        due: Option<TodoDue>,
        description: String,
        percent_complete: u8,
    ) {
        let trimmed = summary.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut item = TodoItem::new(EventUid::generate(), calendar_id, trimmed);
        item.priority = priority.min(9);
        item.due = due;
        item.description = description.trim().to_owned();
        item.percent_complete = percent_complete.min(100);
        item.last_modified = Some(self.now_utc());
        let root = self.vdir_root_path();
        match TodoRepository::save_to_vdir(&root, &item) {
            Ok(_) => {
                let mut list = self.todos.get_untracked();
                list.insert(0, item);
                self.todos.set(list);
                self.status_text.set(format!("Added task \"{trimmed}\""));
                notifications::success(format!("Added task \"{trimmed}\""));
            }
            Err(error) => notifications::error(format!("Could not save task: {error}")),
        }
    }

    pub fn update_todo(self, mut updated: TodoItem) {
        let trimmed = updated.summary.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        updated.summary = trimmed.clone();
        updated.description = updated.description.trim().to_owned();
        updated.priority = updated.priority.min(9);
        updated.percent_complete = updated.percent_complete.min(100);
        updated.last_modified = Some(self.now_utc());

        let root = self.vdir_root_path();
        let mut list = self.todos.get_untracked();
        let Some(pos) = list.iter().position(|t| t.uid == updated.uid) else {
            return;
        };
        let old_calendar = list[pos].calendar_id.clone();
        match TodoRepository::save_to_vdir(&root, &updated) {
            Ok(_) => {
                if old_calendar != updated.calendar_id {
                    let _ = TodoRepository::delete_from_vdir(&root, &old_calendar, &updated.uid);
                }
                list[pos] = updated;
                self.todos.set(list);
                let msg = format!("Updated task \"{trimmed}\"");
                self.status_text.set(msg.clone());
                notifications::success(msg);
            }
            Err(error) => notifications::error(format!("Could not update task: {error}")),
        }
    }

    pub fn schedule_todo_time_block(
        self,
        uid: &EventUid,
        target_date: Option<NaiveDate>,
        duration_minutes: i64,
    ) -> bool {
        let Some(todo) = self
            .todos
            .get_untracked()
            .into_iter()
            .find(|t| &t.uid == uid)
        else {
            return false;
        };
        let dur = duration_minutes.max(15);
        let day = target_date.unwrap_or_else(|| self.anchor_date.get_untracked());
        let zone = self.prefs.snapshot().display_zone();
        let window = DateWindow::single_day(day);
        let occs = self
            .store
            .with_value(|store| store.borrow().occurrences(window, zone));
        let hours = WorkHours {
            start: NaiveTime::from_hms_opt(8, 0, 0).unwrap_or(NaiveTime::MIN),
            end: NaiveTime::from_hms_opt(20, 0, 0).unwrap_or(NaiveTime::MIN),
            weekdays_only: false,
        };
        let timing = if let Some(slot) =
            suggest_free_slots(&occs, window, zone, Duration::minutes(dur), hours)
                .into_iter()
                .next()
        {
            let start_naive = slot.start.with_timezone(&zone).naive_local();
            EventTiming::zoned(zone, start_naive, start_naive + Duration::minutes(dur))
        } else {
            let start_t = NaiveTime::from_hms_opt(9, 0, 0).unwrap_or(NaiveTime::MIN);
            let start_naive = day.and_time(start_t);
            EventTiming::zoned(zone, start_naive, start_naive + Duration::minutes(dur))
        };
        let calendar_id = if self
            .collection_for_untracked(&todo.calendar_id)
            .is_some_and(|c| !c.read_only)
        {
            todo.calendar_id
        } else {
            self.default_writable_calendar()
        };
        let summary = todo.summary.clone();
        let mut draft = EventDraft::new(calendar_id, timing);
        draft.summary = todo.summary;
        draft.description = todo.description;
        draft.categories = vec!["time-block".to_owned()];

        match self.save_editor(EditorMode::Create, draft, EditScope::Series) {
            Ok(()) => {
                self.subpage.set(None);
                if self.view.get_untracked() == CalendarView::Year {
                    self.view.set(CalendarView::Week);
                }
                let msg = format!("Scheduled time block for \"{summary}\"");
                self.status_text.set(msg.clone());
                notifications::success(msg);
                true
            }
            Err(error) => {
                notifications::error(error);
                false
            }
        }
    }

    pub fn delete_todo(self, uid: &EventUid) {
        let root = self.vdir_root_path();
        let mut list = self.todos.get_untracked();
        if let Some(pos) = list.iter().position(|t| &t.uid == uid) {
            let removed = list.remove(pos);
            let del_err =
                TodoRepository::delete_from_vdir(&root, &removed.calendar_id, &removed.uid).err();
            self.todos.set(list);
            if let Some(err) = del_err {
                notifications::error(format!("Could not delete task file: {err}"));
            }
            self.status_text
                .set(format!("Deleted task \"{}\"", removed.summary));
        }
    }

    pub fn suggest_free_slots_for(self, date: NaiveDate, duration_minutes: i64) -> Vec<FreeSlot> {
        self.store_version.track();
        let zone = self.display_zone();
        let window = DateWindow::single_day(date);
        let occs = self
            .store
            .with_value(|store| store.borrow().occurrences(window, zone));
        let hours = WorkHours {
            start: NaiveTime::from_hms_opt(8, 0, 0).unwrap_or(NaiveTime::MIN),
            end: NaiveTime::from_hms_opt(20, 0, 0).unwrap_or(NaiveTime::MIN),
            weekdays_only: false,
        };
        suggest_free_slots(
            &occs,
            window,
            zone,
            Duration::minutes(duration_minutes),
            hours,
        )
    }

    pub fn create_calendar(self, name: String, role: PaletteRole, hex: Rgb) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let id = CalendarId::slugify(trimmed);
        let collection = CalendarCollection {
            id,
            display_name: trimmed.to_owned(),
            color: CalendarColor { hex, role },
            visible: true,
            read_only: false,
            source: SourceKind::LocalVdir,
            description: String::new(),
        };
        self.store.with_value(|store| {
            store.borrow_mut().upsert_collection(collection.clone());
        });
        let save_err = self
            .repo
            .with_value(|repo| repo.borrow().save_collection(&collection).err());
        if let Some(err) = save_err {
            notifications::error(format!("Failed to save calendar collection: {err}"));
        }
        self.store_version.update(|v| *v += 1);
        if self.caldav.running.get_untracked() {
            self.caldav.push_new_calendar(collection.clone());
        }
        self.status_text
            .set(format!("Created calendar \"{}\"", collection.display_name));
        notifications::success(format!("Created calendar \"{}\"", collection.display_name));
    }

    pub fn open_ics_document(self, source_label: String, document: IcsDocument) {
        let target = self.default_writable_calendar();
        self.import_preview.set(Some(ImportPreview {
            source_label,
            document,
            target_calendar: target,
        }));
        self.import_gen.update(|g| *g = g.wrapping_add(1));
        self.import_open.set(true);
    }

    pub fn open_ics_path(self, path: &Path) {
        let target = self.default_writable_calendar();
        match storage::load_ics_file(path, &target) {
            Ok(document) => {
                let label = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("event.ics")
                    .to_owned();
                self.open_ics_document(label, document);
            }
            Err(error) => {
                notifications::error(format!("Could not open {}: {error}", path.display()));
            }
        }
    }

    pub fn open_sample_invitation_import(self) {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("bin/calendar/fixtures/invitations/wayland-xdg-review.ics");
        if fixture.is_file() {
            self.open_ics_path(&fixture);
            return;
        }
        let target = self.default_writable_calendar();
        let sample = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Wayland//Invite//EN\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:imported-xdg-demo@wayland.org\r\nSUMMARY:Wayland xdg-toplevel-icon Review\r\nDTSTART;TZID=Asia/Shanghai:20261214T110000\r\nDTEND;TZID=Asia/Shanghai:20261214T120000\r\nLOCATION:Matrix #wayland-protocols\r\nCONFERENCE;VALUE=URI:https://meet.gandesktop.org/toplevel-icon\r\nORGANIZER;CN=Mira Novak:mailto:mira@wayland.freedesktop.org\r\nATTENDEE;CN=Atlas;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:atlas@gds.dev\r\nDESCRIPTION:Review desktop icon protocol wiring in zgui-platform-wayland.\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        if let Ok(document) = IcsDocument::parse(sample.as_bytes(), &target) {
            self.open_ics_document("wayland-xdg-review.ics".to_owned(), document);
        }
    }

    pub fn commit_import(self, target: CalendarId) {
        let Some(preview) = self.import_preview.get_untracked() else {
            return;
        };
        let count = preview.document.events.len();
        let first_sel = preview.document.events.first().map(|e| SelectedEvent {
            uid: e.uid.clone(),
            key: e.timing.key(),
        });
        let mut persist_err = None;
        let res = self.store.with_value(|store| {
            let mut guard = store.borrow_mut();
            let changes = guard.import(preview.document, &target)?;
            persist_err = self.persist_changes(&guard, &changes);
            Ok::<(), StoreError>(())
        });
        match res {
            Ok(()) => {
                if let Some(err) = persist_err {
                    notifications::error(err);
                }
                self.store_version.update(|v| *v += 1);
                if let Some(sel) = first_sel {
                    self.selected.set(Some(sel));
                }
                let msg = format!("Imported {count} event(s) into {target}");
                self.status_text.set(msg.clone());
                notifications::success(msg);
            }
            Err(error) => notifications::error(error.to_string()),
        }
    }

    /// Handles incoming `org.freedesktop.Application` D-Bus single-instance activation events.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn handle_desktop_activation(self, activation: DesktopActivation) {
        let token = match activation {
            DesktopActivation::ActivateWindow { activation_token } => {
                self.status_text
                    .set("Window activated via D-Bus".to_owned());
                activation_token
            }
            DesktopActivation::OpenUris {
                uris,
                activation_token,
            } => {
                for raw in uris {
                    if let Ok(url) = url::Url::parse(&raw) {
                        match url.scheme() {
                            "file" => {
                                if let Ok(path) = url.to_file_path() {
                                    self.open_ics_path(&path);
                                    break;
                                }
                            }
                            "webcal" | "webcals" => {
                                self.open_subscribe_webcal_dialog(raw, String::new());
                                break;
                            }
                            _ => {}
                        }
                    } else {
                        let path = PathBuf::from(&raw);
                        if path.is_file() {
                            self.open_ics_path(&path);
                            break;
                        }
                    }
                }
                activation_token
            }
            DesktopActivation::TriggerAction {
                action,
                activation_token,
                ..
            } => {
                match action {
                    DesktopAction::NewEvent => {
                        self.subpage.set(None);
                        self.open_create_event();
                    }
                    DesktopAction::Today => {
                        self.go_today();
                    }
                    DesktopAction::Custom(other) => {
                        self.status_text.set(format!("Activated action: {other}"));
                    }
                }
                activation_token
            }
        };
        focus_current_window(token.as_deref());
    }

    /// Handles an invoked action from `org.freedesktop.portal.Notification::ActionInvoked`.
    pub fn handle_notification_action(self, event: NotificationActionEvent) {
        match event.action.as_str() {
            "open" => {
                if let Some(target) = event.target.as_deref()
                    && let Some((uid, occ)) = decode_open_event_target(target)
                {
                    let zone = self.prefs.snapshot().display_zone();
                    let date = self
                        .store
                        .with_value(|store| {
                            store
                                .borrow()
                                .find(&uid, Some(occ))
                                .map(|ev| ev.timing.in_zone(zone).first_day())
                        })
                        .unwrap_or_else(|| match occ {
                            OccurrenceKey::Date(d) => d,
                            OccurrenceKey::Floating(dt) => dt.date(),
                            OccurrenceKey::Instant(utc) => utc.with_timezone(&zone).date_naive(),
                        });
                    self.subpage.set(None);
                    self.select_date(date);
                    self.selected.set(Some(SelectedEvent { uid, key: occ }));
                }
                focus_current_window(None);
            }
            "snooze" => {
                if let Some(target) = event.target.as_deref()
                    && let Some((key, mins)) = decode_reminder_action_target(target)
                {
                    self.snooze_reminder(&key, mins.max(1));
                }
            }
            "dismiss" => {
                if let Some(target) = event.target.as_deref()
                    && let Some((key, _)) = decode_reminder_action_target(target)
                {
                    self.dismiss_reminder(&key);
                }
            }
            "join" => {
                if let Some(url) = event.target.as_deref() {
                    self.join_conference(url);
                }
            }
            _ => {}
        }
    }

    /// Handles `org.freedesktop.login1` suspend resume and `org.freedesktop.timedate1` timezone
    /// change events from the system D-Bus, refreshing the Now indicator and re-evaluating alarms.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn handle_system_clock_event(self, event: SystemClockEvent) {
        match event {
            SystemClockEvent::ResumedFromSleep => {
                self.store_version.update(|v| *v += 1);
                let _ = self.reminder_plan();
                self.status_text
                    .set("Refreshed schedule & reminders after suspend resume".to_owned());
            }
            SystemClockEvent::TimezoneChanged(next_tz) => {
                if let Some(tz_name) = next_tz
                    && tz_name.parse::<Tz>().is_ok()
                {
                    let display = tz_name.clone();
                    self.prefs.edit(|p| p.display_tz = tz_name);
                    self.status_text
                        .set(format!("System timezone updated to {display}"));
                    notifications::info(format!("System timezone changed to {display}"));
                }
                self.store_version.update(|v| *v += 1);
            }
        }
    }

    pub fn reminder_plan(self) -> ReminderPlan {
        self.store_version.track();
        let now = self.now_utc();
        let zone = self.display_zone();
        let window = self
            .reminders
            .with_value(|sched| sched.borrow().window(now, zone));
        let occs = self
            .store
            .with_value(|store| store.borrow().occurrences(window, zone));
        self.reminders
            .with_value(|sched| sched.borrow_mut().evaluate(&occs, zone, now))
    }

    pub fn dismiss_reminder(self, key: &ReminderKey) {
        self.reminders
            .with_value(|sched| sched.borrow_mut().dismiss(key));
        self.persist_reminders();
        self.store_version.update(|v| *v += 1);
    }

    pub fn snooze_reminder(self, key: &ReminderKey, minutes: i64) {
        let until = self.now_utc() + Duration::minutes(minutes);
        self.reminders
            .with_value(|sched| sched.borrow_mut().snooze(key, until));
        self.persist_reminders();
        self.store_version.update(|v| *v += 1);
        notifications::info(format!("Reminder snoozed for {minutes}m"));
    }

    fn persist_reminders(self) {
        if self.headless {
            return;
        }
        let Some(path) = default_reminder_state_path() else {
            return;
        };
        let now = self.now_utc();
        let mut persisted = ReminderStateStore::load(&path).unwrap_or_default();
        self.reminders.with_value(|sched| {
            persisted.sync_from_scheduler(&sched.borrow(), now);
        });
        let _ = persisted.prune_older_than(now - Duration::days(30));
        let _ = persisted.save(&path);
    }

    pub fn trigger_test_reminder(self) {
        let summary = self
            .selected_occurrence_untracked()
            .map(|o| o.event.summary.clone())
            .unwrap_or_else(|| "Upcoming Event".to_owned());
        let msg = format!("Reminder: \"{summary}\" starts in 15 min");
        self.status_text.set(msg.clone());
        notifications::info(msg.clone());
        if !self.headless
            && let Some(gds) = Gds::try_current()
        {
            notify_background(
                &gds.tasks().scope(),
                DesktopNotification {
                    id: format!("gds-calendar:test:{}", self.now_utc().timestamp()),
                    title: format!("GDS Calendar · {summary}"),
                    body: msg,
                    urgency: NotificationUrgency::Normal,
                },
            );
        }
    }

    pub fn join_conference(self, url: &str) {
        if self.headless {
            let msg = format!("Join link: {url}");
            self.status_text.set(msg.clone());
            notifications::info(msg);
            return;
        }
        let target = url.to_owned();
        if let Some(gds) = Gds::try_current() {
            let scope = gds.tasks().scope();
            let opened_label = target.clone();
            drop(gds.tasks().spawn_ui(
                "Open Meeting URL",
                super::portal_io::open_external_uri(scope, target),
                move |result| match result {
                    Ok(Ok(())) => self.status_text.set(format!("Opened {opened_label}")),
                    Ok(Err(error)) => {
                        notifications::error(format!("Could not open meeting URL: {error}"));
                    }
                    Err(error) => {
                        notifications::error(format!("Open URL task failed: {error}"));
                    }
                },
            ));
            return;
        }
        match open::that_detached(url) {
            Ok(()) => self.status_text.set(format!("Opened {url}")),
            Err(error) => notifications::error(format!("Could not open meeting URL: {error}")),
        }
    }

    pub fn current_minute_of_day(self) -> u16 {
        let local = self.now_local();
        let time = local.time();
        (time.hour() * 60 + time.minute()) as u16
    }
}

fn focus_current_window(token: Option<&str>) {
    if let Some(window) = try_use_window() {
        if let Some(tok) = token.filter(|t| !t.is_empty()) {
            gds::ui::window::activate_with_token(&window, tok);
        } else {
            window.focus();
        }
    }
}
