//! CalDAV sync triggers, VTODO tasks, calendar import/creation, D-Bus activation, and reminders.

use std::path::{Path, PathBuf};

use chrono::{Duration, NaiveDate, NaiveTime, Timelike as _};
use chrono_tz::Tz;
use gds::{
    app::Gds,
    service::desktop::{DesktopNotification, NotificationUrgency, notify_background},
    ui::notifications,
};
use zgui::prelude::*;

use super::{CalendarController, ImportPreview, SelectedEvent, SettingsCategory, Subpage, storage};
use crate::entities::{
    CalendarCollection, CalendarColor, CalendarId, ConflictResolution, DateWindow, EventOccurrence,
    EventUid, FreeSlot, IcsDocument, PaletteRole, ReminderKey, ReminderPlan, Rgb, SourceKind,
    StoreError, SyncConflict, TodoDue, TodoItem, TodoRepository, TodoStatus, WorkHours,
    suggest_free_slots,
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

    pub fn create_todo(self, summary: String, priority: u8, due: Option<NaiveDate>) {
        let trimmed = summary.trim();
        if trimmed.is_empty() {
            return;
        }
        let cal = self.default_writable_calendar();
        let mut item = TodoItem::new(EventUid::generate(), cal, trimmed);
        item.priority = priority;
        item.due = due.map(TodoDue::Date);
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
            .join("examples/calendar/fixtures/invitations/wayland-xdg-review.ics");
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
        match activation {
            DesktopActivation::ActivateWindow { .. } => {
                self.status_text
                    .set("Window activated via D-Bus".to_owned());
            }
            DesktopActivation::OpenUris { uris, .. } => {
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
                                notifications::info(format!("Received webcal subscription: {raw}"));
                                self.subpage.set(Some(Subpage::Settings));
                                self.settings_tab.set(SettingsCategory::Storage);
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
            }
            DesktopActivation::TriggerAction { action, .. } => match action {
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
            },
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

    pub fn next_upcoming_events(self, limit: usize) -> Vec<EventOccurrence> {
        self.store_version.track();
        let now = self.now_utc();
        let zone = self.display_zone();
        let today = now.with_timezone(&zone).date_naive();
        let window = DateWindow::new(today, today + Duration::days(7));
        self.occurrences_in(window)
            .into_iter()
            .filter(|occ| occ.span.end_utc(zone) > now)
            .take(limit)
            .collect()
    }

    pub fn dismiss_reminder(self, key: &ReminderKey) {
        self.reminders
            .with_value(|sched| sched.borrow_mut().dismiss(key));
        self.store_version.update(|v| *v += 1);
    }

    pub fn snooze_reminder(self, key: &ReminderKey, minutes: i64) {
        let until = self.now_utc() + Duration::minutes(minutes);
        self.reminders
            .with_value(|sched| sched.borrow_mut().snooze(key, until));
        self.store_version.update(|v| *v += 1);
        notifications::info(format!("Reminder snoozed for {minutes}m"));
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
        match open::that_detached(url) {
            Ok(()) => {
                self.status_text.set(format!("Opened {url}"));
            }
            Err(error) => {
                notifications::error(format!("Could not open meeting URL: {error}"));
            }
        }
    }

    pub fn current_minute_of_day(self) -> u16 {
        let local = self.now_local();
        let time = local.time();
        (time.hour() * 60 + time.minute()) as u16
    }
}
