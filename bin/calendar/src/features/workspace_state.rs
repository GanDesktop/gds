//! Window-scoped reactive calendar controller owning store, repository, reminders, clipboard,
//! D-Bus activation dispatch, timeline reschedule workflows, and UI state.

mod accounts_sync;
mod caldav_sync;
mod clipboard;
mod events;
mod portal_io;
mod preferences;
mod storage;
mod sync_tasks;
mod watch;

pub use accounts_sync::{AccountDialogMode, AccountsSyncService};
pub use caldav_sync::CalDavSyncService;
pub use preferences::{
    CalendarPreferences, PreferencesService, RightPaneTab, WeekStartPref, date_in_same_period,
    default_config_path as default_preferences_path, load_from_disk as load_preferences_from_disk,
};
pub use storage::{DEMO_TODAY, default_vdir_root, open_vdir};

use std::{cell::RefCell, path::PathBuf};

use chrono::{DateTime, Datelike as _, Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use zgui::prelude::*;

#[cfg(feature = "calendar-e2e")]
use crate::entities::ItipMethod;
use crate::{
    entities::{
        CalendarCollection, CalendarEvent, CalendarId, CalendarStore, ChangeSet, DateWindow,
        EditScope, EventDraft, EventOccurrence, EventQuery, EventUid, IcsDocument, MoveTarget,
        OccurrenceKey, PartStat, ReminderConfig, ReminderScheduler, ReminderStateStore,
        ResizeTarget, SecondaryCalendar, TimelineScale, TodoItem, TodoRepository, VdirError,
        VdirRepository, WeekStart, YearDisplayMode, default_reminder_state_path,
    },
    shared::time::{format_date_long, shift_months},
};

const MAX_CLIPBOARD_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CalendarView {
    Month,
    #[default]
    Week,
    Day,
    Agenda,
    Year,
}

impl CalendarView {
    pub const ALL: [Self; 5] = [Self::Month, Self::Week, Self::Day, Self::Agenda, Self::Year];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Month => "month",
            Self::Week => "week",
            Self::Day => "day",
            Self::Agenda => "agenda",
            Self::Year => "year",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Month => "cal-view-month",
            Self::Week => "cal-view-week",
            Self::Day => "cal-view-day",
            Self::Agenda => "cal-view-agenda",
            Self::Year => "cal-view-year",
        }
    }

    pub fn from_str_opt(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "month" | "m" => Some(Self::Month),
            "week" | "w" => Some(Self::Week),
            "day" | "d" => Some(Self::Day),
            "agenda" | "a" => Some(Self::Agenda),
            "year" | "y" => Some(Self::Year),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsCategory {
    Appearance,
    #[default]
    Calendar,
    Storage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Subpage {
    Settings,
    Shortcuts,
    Tasks,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedEvent {
    pub uid: EventUid,
    pub key: OccurrenceKey,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorMode {
    Create,
    Edit {
        uid: EventUid,
        occurrence: OccurrenceKey,
        recurring: bool,
    },
}

#[derive(Clone, Debug)]
pub struct EditorRequest {
    pub mode: EditorMode,
    pub draft: EventDraft,
    pub scope: EditScope,
}

#[derive(Clone, Debug)]
pub struct DeletePrompt {
    pub uid: EventUid,
    pub occurrence: OccurrenceKey,
    pub summary: String,
    pub recurring: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RescheduleOp {
    Move(MoveTarget),
    Resize(ResizeTarget),
}

#[derive(Clone, Debug)]
pub struct PendingReschedule {
    pub occurrence: EventOccurrence,
    pub op: RescheduleOp,
    pub preview_label: String,
}

#[derive(Clone, Debug)]
pub enum ContextMenuTarget {
    Event(EventOccurrence),
    Cell { date: NaiveDate, hour: Option<u32> },
}

#[derive(Clone, Debug)]
pub struct ContextMenuState {
    pub target: ContextMenuTarget,
    pub position: (f32, f32),
}

#[derive(Clone, Debug)]
pub struct ImportPreview {
    pub source_label: String,
    pub document: IcsDocument,
    pub target_calendar: CalendarId,
}

#[derive(Clone, Debug)]
pub struct LaunchContext {
    pub initial_date: NaiveDate,
    pub initial_view: CalendarView,
    pub cli_ics_files: Vec<PathBuf>,
    pub fixed_now: Option<DateTime<Utc>>,
    pub headless: bool,
    pub auto_caldav_demo: bool,
    pub open_new_event: bool,
}

#[derive(Clone, Copy)]
pub struct CalendarController {
    pub prefs: PreferencesService,
    pub caldav: CalDavSyncService,
    pub accounts: AccountsSyncService,
    store: StoredValue<RefCell<CalendarStore>, LocalStorage>,
    repo: StoredValue<RefCell<VdirRepository>, LocalStorage>,
    reminders: StoredValue<RefCell<ReminderScheduler>, LocalStorage>,
    fixed_now: StoredValue<Option<DateTime<Utc>>, LocalStorage>,
    headless: bool,

    pub store_version: RwSignal<u64, LocalStorage>,
    pub todos: RwSignal<Vec<TodoItem>, LocalStorage>,
    pub view: RwSignal<CalendarView, LocalStorage>,
    pub year_mode: RwSignal<YearDisplayMode, LocalStorage>,
    pub right_pane_tab: RwSignal<RightPaneTab, LocalStorage>,
    pub tasks_dock_open: RwSignal<bool, LocalStorage>,
    pub anchor_date: RwSignal<NaiveDate, LocalStorage>,
    pub selected_date: RwSignal<NaiveDate, LocalStorage>,
    pub mini_month: RwSignal<NaiveDate, LocalStorage>,
    pub selected: RwSignal<Option<SelectedEvent>, LocalStorage>,
    pub subpage: RwSignal<Option<Subpage>, LocalStorage>,
    pub settings_tab: RwSignal<SettingsCategory, LocalStorage>,

    pub quick_add_open: RwSignal<bool, LocalStorage>,
    pub quick_add_text: RwSignal<String, LocalStorage>,
    pub command_palette_open: RwSignal<bool, LocalStorage>,
    pub command_palette_gen: RwSignal<u64, LocalStorage>,
    pub search_open: RwSignal<bool, LocalStorage>,
    pub search_query: RwSignal<String, LocalStorage>,

    pub editor_open: RwSignal<bool, LocalStorage>,
    pub editor_gen: RwSignal<u64, LocalStorage>,
    pub editor_request: RwSignal<Option<EditorRequest>, LocalStorage>,

    pub new_calendar_open: RwSignal<bool, LocalStorage>,
    pub new_calendar_gen: RwSignal<u64, LocalStorage>,

    pub import_open: RwSignal<bool, LocalStorage>,
    pub import_gen: RwSignal<u64, LocalStorage>,
    pub import_preview: RwSignal<Option<ImportPreview>, LocalStorage>,

    pub delete_open: RwSignal<bool, LocalStorage>,
    pub delete_gen: RwSignal<u64, LocalStorage>,
    pub delete_prompt: RwSignal<Option<DeletePrompt>, LocalStorage>,

    pub go_to_date_open: RwSignal<bool, LocalStorage>,
    pub go_to_date_gen: RwSignal<u64, LocalStorage>,

    pub reschedule_open: RwSignal<bool, LocalStorage>,
    pub reschedule_gen: RwSignal<u64, LocalStorage>,
    pub reschedule_prompt: RwSignal<Option<PendingReschedule>, LocalStorage>,

    pub context_menu: RwSignal<Option<ContextMenuState>, LocalStorage>,
    pub context_menu_gen: RwSignal<u64, LocalStorage>,
    pub quick_peek: RwSignal<Option<(f32, f32)>, LocalStorage>,

    pub about_open: RwSignal<bool, LocalStorage>,

    pub copied_event: RwSignal<Option<EventDraft>, LocalStorage>,
    pub status_text: RwSignal<String, LocalStorage>,
    pub last_reply_ics: RwSignal<Option<String>, LocalStorage>,
}

impl CalendarController {
    pub fn new(
        prefs: PreferencesService,
        repo: VdirRepository,
        store: CalendarStore,
        launch: LaunchContext,
    ) -> Self {
        let anchor = launch.initial_date;
        let mini = anchor.with_day(1).unwrap_or(anchor);
        let vdir_root = repo.root().to_path_buf();
        let initial_todos = TodoRepository::load_from_vdir(&vdir_root).unwrap_or_default();
        let snap = prefs.snapshot();
        let initial_tab = if snap.tasks_dock_open {
            RightPaneTab::Tasks
        } else {
            snap.right_pane_tab
        };
        let tasks_dock_open = snap.tasks_dock_open;
        let caldav = CalDavSyncService::new(&vdir_root);
        let accounts = AccountsSyncService::new(launch.headless);
        let mut scheduler = ReminderScheduler::new(ReminderConfig::default());
        if !launch.headless
            && let Some(path) = default_reminder_state_path()
            && let Ok(persisted) = ReminderStateStore::load(&path)
        {
            persisted.apply_to_scheduler(&mut scheduler);
        }
        let controller = Self {
            prefs,
            caldav,
            accounts,
            store: StoredValue::new_local(RefCell::new(store)),
            repo: StoredValue::new_local(RefCell::new(repo)),
            reminders: StoredValue::new_local(RefCell::new(scheduler)),
            fixed_now: StoredValue::new_local(launch.fixed_now),
            headless: launch.headless,
            store_version: RwSignal::new_local(0),
            todos: RwSignal::new_local(initial_todos),
            view: RwSignal::new_local(launch.initial_view),
            year_mode: RwSignal::new_local(YearDisplayMode::Heatmap),
            right_pane_tab: RwSignal::new_local(initial_tab),
            tasks_dock_open: RwSignal::new_local(tasks_dock_open),
            anchor_date: RwSignal::new_local(anchor),
            selected_date: RwSignal::new_local(anchor),
            mini_month: RwSignal::new_local(mini),
            selected: RwSignal::new_local(None),
            subpage: RwSignal::new_local(None),
            settings_tab: RwSignal::new_local(SettingsCategory::Calendar),
            quick_add_open: RwSignal::new_local(false),
            quick_add_text: RwSignal::new_local(String::new()),
            command_palette_open: RwSignal::new_local(false),
            command_palette_gen: RwSignal::new_local(0),
            search_open: RwSignal::new_local(false),
            search_query: RwSignal::new_local(String::new()),
            editor_open: RwSignal::new_local(false),
            editor_gen: RwSignal::new_local(0),
            editor_request: RwSignal::new_local(None),
            new_calendar_open: RwSignal::new_local(false),
            new_calendar_gen: RwSignal::new_local(0),
            import_open: RwSignal::new_local(false),
            import_gen: RwSignal::new_local(0),
            import_preview: RwSignal::new_local(None),
            delete_open: RwSignal::new_local(false),
            delete_gen: RwSignal::new_local(0),
            delete_prompt: RwSignal::new_local(None),
            go_to_date_open: RwSignal::new_local(false),
            go_to_date_gen: RwSignal::new_local(0),
            reschedule_open: RwSignal::new_local(false),
            reschedule_gen: RwSignal::new_local(0),
            reschedule_prompt: RwSignal::new_local(None),
            context_menu: RwSignal::new_local(None),
            context_menu_gen: RwSignal::new_local(0),
            quick_peek: RwSignal::new_local(None),
            about_open: RwSignal::new_local(false),
            copied_event: RwSignal::new_local(None),
            status_text: RwSignal::new_local(String::new()),
            last_reply_ics: RwSignal::new_local(None),
        };

        controller.select_first_event_on(anchor);

        if let Some(first_ics) = launch.cli_ics_files.first() {
            controller.open_ics_path(first_ics);
        }

        if !launch.headless {
            watch::start_vdir_watcher(vdir_root, move || controller.reload_from_vdir());
        }

        if launch.auto_caldav_demo {
            controller.start_caldav_sync();
        }

        if launch.open_new_event {
            controller.open_create_event();
        }

        controller
    }

    fn persist_changes(self, guard: &CalendarStore, changes: &ChangeSet) -> Option<String> {
        self.repo
            .with_value(|repo| repo.borrow_mut().persist_checked(guard, changes).err())
            .map(|err| match err {
                VdirError::ExternalModification(ext) => format!(
                    "External vdir change detected for {} ({}); saved locally without clobbering",
                    ext.resource.uid,
                    ext.path.display()
                ),
                other => format!("Failed to persist calendar changes: {other}"),
            })
    }

    pub fn now_utc(self) -> DateTime<Utc> {
        self.fixed_now.get_value().unwrap_or_else(Utc::now)
    }

    pub fn today_untracked(self) -> NaiveDate {
        let zone = self.prefs.snapshot().display_zone();
        self.now_utc().with_timezone(&zone).date_naive()
    }

    pub fn now_local_untracked(self) -> chrono::NaiveDateTime {
        let zone = self.prefs.snapshot().display_zone();
        self.now_utc().with_timezone(&zone).naive_local()
    }

    pub fn today(self) -> NaiveDate {
        let zone = self.display_zone();
        self.now_utc().with_timezone(&zone).date_naive()
    }

    pub fn now_local(self) -> chrono::NaiveDateTime {
        let zone = self.display_zone();
        self.now_utc().with_timezone(&zone).naive_local()
    }

    pub fn display_zone(self) -> Tz {
        self.prefs.signal().with(|p| p.display_zone())
    }

    pub fn secondary_zone(self) -> Option<Tz> {
        self.prefs.signal().with(|p| p.secondary_zone())
    }

    pub fn week_start(self) -> WeekStart {
        self.prefs.signal().with(|p| WeekStart::from(p.week_start))
    }

    pub fn use_24h(self) -> bool {
        self.prefs.signal().with(|p| p.use_24h)
    }

    pub fn show_iso_weeks(self) -> bool {
        self.prefs.signal().with(|p| p.show_iso_weeks)
    }

    pub fn secondary_calendar(self) -> SecondaryCalendar {
        self.prefs.signal().with(|p| p.secondary_calendar)
    }

    pub fn show_secondary_tz_gutter(self) -> bool {
        self.prefs.signal().with(|p| p.show_secondary_tz_gutter)
    }

    pub fn is_headless(self) -> bool {
        self.headless
    }

    pub fn timeline_scale(self) -> TimelineScale {
        self.prefs
            .signal()
            .with(|p| TimelineScale::new(p.timeline_px_per_hour, p.timeline_snap_minutes))
    }

    pub fn default_event_duration_min(self) -> u16 {
        self.prefs
            .signal()
            .with(|p| p.default_event_duration_min.max(1))
    }

    pub fn zoom_timeline_in(self) {
        self.prefs.edit(|p| {
            let next =
                TimelineScale::new(p.timeline_px_per_hour, p.timeline_snap_minutes).zoom_in();
            p.timeline_px_per_hour = next.px_per_hour;
        });
    }

    pub fn zoom_timeline_out(self) {
        self.prefs.edit(|p| {
            let next =
                TimelineScale::new(p.timeline_px_per_hour, p.timeline_snap_minutes).zoom_out();
            p.timeline_px_per_hour = next.px_per_hour;
        });
    }

    pub fn reset_timeline_zoom(self) {
        self.prefs.edit(|p| {
            let next =
                TimelineScale::new(p.timeline_px_per_hour, p.timeline_snap_minutes).reset_zoom();
            p.timeline_px_per_hour = next.px_per_hour;
        });
    }

    pub fn set_timeline_snap_minutes(self, snap: u16) {
        self.prefs.edit(|p| {
            p.timeline_snap_minutes = TimelineScale::new(p.timeline_px_per_hour, snap).snap_minutes;
        });
    }

    pub fn user_email(self) -> String {
        self.prefs.signal().with(|p| p.user_email.clone())
    }

    pub fn vdir_root_display(self) -> String {
        self.repo
            .with_value(|repo| repo.borrow().root().display().to_string())
    }

    pub fn vdir_root_path(self) -> PathBuf {
        self.repo
            .with_value(|repo| repo.borrow().root().to_path_buf())
    }

    pub fn snapshot_store(self) -> CalendarStore {
        self.store.with_value(|store| store.borrow().clone())
    }

    pub fn snapshot_collections_and_events(self) -> (Vec<CalendarCollection>, Vec<CalendarEvent>) {
        self.store.with_value(|store| {
            let guard = store.borrow();
            let cols = guard.collections().to_vec();
            let events = guard.events().iter().map(|e| (**e).clone()).collect();
            (cols, events)
        })
    }

    pub fn replace_store(self, next: CalendarStore) {
        self.store.with_value(|store| *store.borrow_mut() = next);
        self.store_version.update(|v| *v += 1);
    }

    pub fn collections(self) -> Vec<CalendarCollection> {
        self.store_version.track();
        self.store
            .with_value(|store| store.borrow().collections().to_vec())
    }

    pub fn collection_for_untracked(self, id: &CalendarId) -> Option<CalendarCollection> {
        self.store
            .with_value(|store| store.borrow().collection(id).cloned())
    }

    pub fn collection_for(self, id: &CalendarId) -> Option<CalendarCollection> {
        self.store_version.track();
        self.store
            .with_value(|store| store.borrow().collection(id).cloned())
    }

    pub fn collection_event_count(self, id: &CalendarId) -> usize {
        self.store_version.track();
        self.store.with_value(|store| {
            store
                .borrow()
                .events()
                .iter()
                .filter(|e| &e.calendar_id == id && !e.is_override())
                .count()
        })
    }

    pub fn default_writable_calendar(self) -> CalendarId {
        self.store.with_value(|store| {
            let guard = store.borrow();
            guard
                .collections()
                .iter()
                .find(|c| !c.read_only && c.visible)
                .or_else(|| guard.collections().iter().find(|c| !c.read_only))
                .or_else(|| guard.collections().first())
                .map(|c| c.id.clone())
                .unwrap_or_else(|| CalendarId::slugify("work"))
        })
    }

    pub fn occurrences_in(self, window: DateWindow) -> Vec<EventOccurrence> {
        self.store_version.track();
        let zone = self.display_zone();
        let show_declined = self.prefs.signal().with(|p| p.show_declined);
        let user_email = self.user_email();
        let query_text = self.search_query.get();
        let filter_active = self.search_open.get() && !query_text.trim().is_empty();
        let query = EventQuery {
            text: query_text,
            include_cancelled: true,
            ..EventQuery::default()
        };

        self.store.with_value(|store| {
            store
                .borrow()
                .occurrences(window, zone)
                .into_iter()
                .filter(|occ| {
                    if !show_declined
                        && occ
                            .event
                            .attendee(&user_email)
                            .is_some_and(|a| a.partstat == PartStat::Declined)
                    {
                        return false;
                    }
                    !filter_active || query.matches(occ)
                })
                .collect()
        })
    }

    pub fn selected_occurrence_untracked(self) -> Option<EventOccurrence> {
        let sel = self.selected.get_untracked()?;
        let zone = self.prefs.snapshot().display_zone();
        let anchor = self.anchor_date.get_untracked();
        let window = DateWindow::new(anchor - Duration::days(45), anchor + Duration::days(60));
        self.store.with_value(|store| {
            let guard = store.borrow();
            let list = guard.occurrences(window, zone);
            if let Some(found) = list
                .into_iter()
                .find(|o| o.event.uid == sel.uid && o.key == sel.key)
            {
                return Some(found);
            }
            guard
                .find(&sel.uid, Some(sel.key))
                .map(|event| EventOccurrence {
                    key: sel.key,
                    span: event.timing.in_zone(zone),
                    event: event.clone(),
                })
        })
    }

    pub fn selected_occurrence(self) -> Option<EventOccurrence> {
        self.store_version.track();
        let sel = self.selected.get()?;
        let zone = self.display_zone();
        let anchor = self.anchor_date.get_untracked();
        let window = DateWindow::new(anchor - Duration::days(45), anchor + Duration::days(60));
        self.store.with_value(|store| {
            let guard = store.borrow();
            let list = guard.occurrences(window, zone);
            if let Some(found) = list
                .into_iter()
                .find(|o| o.event.uid == sel.uid && o.key == sel.key)
            {
                return Some(found);
            }
            guard
                .find(&sel.uid, Some(sel.key))
                .map(|event| EventOccurrence {
                    key: sel.key,
                    span: event.timing.in_zone(zone),
                    event: event.clone(),
                })
        })
    }

    pub fn select_first_event_on(self, date: NaiveDate) {
        let zone = self.prefs.snapshot().display_zone();
        let occs = self.store.with_value(|store| {
            store
                .borrow()
                .occurrences(DateWindow::single_day(date), zone)
        });
        let picked = occs
            .iter()
            .find(|o| o.event.itip_method.is_some())
            .or_else(|| {
                occs.iter()
                    .find(|o| !o.event.attendees.is_empty() && o.event.conference_url.is_some())
            })
            .or_else(|| occs.iter().find(|o| !o.event.timing.is_all_day()))
            .or_else(|| occs.first())
            .map(|o| SelectedEvent {
                uid: o.event.uid.clone(),
                key: o.key,
            });
        self.selected.set(picked);
    }

    #[cfg(feature = "calendar-e2e")]
    pub fn select_first_invitation(self) -> bool {
        let zone = self.prefs.snapshot().display_zone();
        let found = self.store.with_value(|store| {
            store
                .borrow()
                .events()
                .iter()
                .find(|e| e.itip_method == Some(ItipMethod::Request))
                .map(|e| {
                    let day = e.timing.in_zone(zone).first_day();
                    let sel = SelectedEvent {
                        uid: e.uid.clone(),
                        key: e.recurrence_id.unwrap_or_else(|| e.timing.key()),
                    };
                    (day, sel)
                })
        });
        if let Some((day, sel)) = found {
            self.select_date(day);
            self.selected.set(Some(sel));
            true
        } else {
            false
        }
    }

    pub fn select_occurrence(self, occ: &EventOccurrence, _open_modal_if_narrow: bool) {
        let day = occ.span.first_day();
        self.selected_date.set(day);
        self.selected.set(Some(SelectedEvent {
            uid: occ.event.uid.clone(),
            key: occ.key,
        }));
    }

    pub fn select_day_overview(self, date: NaiveDate) {
        self.select_date(date);
        self.clear_selected_event();
        self.open_right_pane(RightPaneTab::Details);
    }

    pub fn clear_selected_event(self) {
        self.selected.set(None);
    }

    pub fn set_view(self, view: CalendarView) {
        self.subpage.set(None);
        self.view.set(view);
    }

    pub fn select_date(self, date: NaiveDate) {
        self.selected_date.set(date);
        self.anchor_date.set(date);
        self.mini_month.set(date.with_day(1).unwrap_or(date));
    }

    pub fn drill_to_day(self, date: NaiveDate) {
        self.subpage.set(None);
        self.select_date(date);
        self.view.set(CalendarView::Day);
    }

    pub fn jump_to_month(self, first_day: NaiveDate) {
        self.subpage.set(None);
        self.select_date(first_day);
        self.view.set(CalendarView::Month);
    }

    pub fn go_today(self) {
        let today = self.today_untracked();
        self.subpage.set(None);
        self.select_date(today);
        self.status_text.set(format_date_long(today));
    }

    pub fn navigate(self, forward: bool) {
        let delta = if forward { 1 } else { -1 };
        let current = self.anchor_date.get_untracked();
        let next = match self.view.get_untracked() {
            CalendarView::Month => shift_months(current, delta),
            CalendarView::Week => current + Duration::days(7 * i64::from(delta)),
            CalendarView::Day => current + Duration::days(i64::from(delta)),
            CalendarView::Agenda => current + Duration::days(14 * i64::from(delta)),
            CalendarView::Year => shift_months(current, 12 * delta),
        };
        self.select_date(next);
    }

    pub fn toggle_calendar_visible(self, id: &CalendarId) {
        let visible = self.store.with_value(|store| {
            let mut guard = store.borrow_mut();
            let next = guard.collection(id).is_none_or(|c| !c.visible);
            guard.set_visible(id, next);
            next
        });
        self.store_version.update(|v| *v += 1);
        self.status_text.set(if visible {
            format!("Shown calendar {id}")
        } else {
            format!("Hidden calendar {id}")
        });
    }
}

/// Helper returning a realistic fixed demo timestamp (`2026-12-13 13:45` in `zone`) for gallery
/// captures so the "Now" line and upcoming countdown are vivid and reproducible.
#[cfg(feature = "calendar-e2e")]
pub fn demo_fixed_now(zone: Tz) -> DateTime<Utc> {
    use chrono::{NaiveTime, TimeZone as _};
    let naive = chrono::NaiveDateTime::new(
        storage::DEMO_TODAY,
        NaiveTime::from_hms_opt(13, 45, 0).unwrap_or(NaiveTime::MIN),
    );
    zone.from_local_datetime(&naive)
        .earliest()
        .map_or_else(|| naive.and_utc(), |dt| dt.with_timezone(&Utc))
}
