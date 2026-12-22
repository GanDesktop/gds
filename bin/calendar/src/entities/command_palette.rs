//! UI-free unified Spotlight command palette engine ranking all-time events, Quick-Add
//! natural-language input, built-in actions, and calendar visibility toggles.

use chrono::{Duration, NaiveDate, NaiveTime};
use chrono_tz::Tz;

use super::{
    CalendarId, CalendarStore, EventUid, OccurrenceKey, OccurrenceSpan, QuickAddContext,
    QuickAddPreview, QuickAddTokenKind,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    SelectEvent {
        uid: EventUid,
        key: OccurrenceKey,
        date: NaiveDate,
    },
    QuickAdd {
        raw_text: String,
    },
    SwitchView(String),
    GoToday,
    NewEvent,
    ToggleCalendar(CalendarId),
    SyncAll,
    OpenTasks,
    OpenSettings,
    ImportFile,
    ToggleLowNoise,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    pub id: String,
    pub category: &'static str,
    pub title: String,
    pub subtitle: String,
    pub action: PaletteAction,
    pub score: i32,
}

struct ActionDef {
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    keywords: &'static [&'static str],
    empty_score: i32,
    action: fn() -> PaletteAction,
}

const BUILTIN_ACTIONS: &[ActionDef] = &[
    ActionDef {
        id: "action:new-event",
        title: "New Event",
        subtitle: "Create a new event (Ctrl+N)",
        keywords: &["new", "create", "add", "event", "新建", "创建", "日程"],
        empty_score: 72,
        action: || PaletteAction::NewEvent,
    },
    ActionDef {
        id: "action:go-today",
        title: "Go to Today",
        subtitle: "Jump to today's date (T)",
        keywords: &["today", "now", "jump", "今天", "今日"],
        empty_score: 70,
        action: || PaletteAction::GoToday,
    },
    ActionDef {
        id: "action:sync-all",
        title: "Sync All Accounts",
        subtitle: "Synchronize CalDAV and webcal feeds (Ctrl+R)",
        keywords: &["sync", "caldav", "refresh", "reload", "同步", "刷新"],
        empty_score: 68,
        action: || PaletteAction::SyncAll,
    },
    ActionDef {
        id: "action:toggle-low-noise",
        title: "Toggle Low-Noise Mode",
        subtitle: "Switch calm focus view without timestamps or inspector",
        keywords: &[
            "noise",
            "low-noise",
            "focus",
            "calm",
            "zen",
            "minimal",
            "专注",
            "低噪",
            "免打扰",
        ],
        empty_score: 66,
        action: || PaletteAction::ToggleLowNoise,
    },
    ActionDef {
        id: "action:open-tasks",
        title: "Open Tasks",
        subtitle: "View and manage VTODO tasks (Ctrl+T)",
        keywords: &["task", "tasks", "todo", "vtodo", "任务", "待办"],
        empty_score: 64,
        action: || PaletteAction::OpenTasks,
    },
    ActionDef {
        id: "action:open-settings",
        title: "Open Settings",
        subtitle: "Configure calendar preferences and accounts (Ctrl+,)",
        keywords: &["setting", "settings", "pref", "preferences", "设置", "偏好"],
        empty_score: 62,
        action: || PaletteAction::OpenSettings,
    },
    ActionDef {
        id: "action:import-file",
        title: "Import .ics / .vcs",
        subtitle: "Import calendar events from a local file (Ctrl+I)",
        keywords: &["import", "ics", "vcs", "file", "导入"],
        empty_score: 60,
        action: || PaletteAction::ImportFile,
    },
    ActionDef {
        id: "action:view-month",
        title: "Switch to Month View",
        subtitle: "View full month grid (Ctrl+1)",
        keywords: &["month", "view", "月", "月视图"],
        empty_score: 52,
        action: || PaletteAction::SwitchView("month".to_owned()),
    },
    ActionDef {
        id: "action:view-week",
        title: "Switch to Week View",
        subtitle: "View 7-day timeline (Ctrl+2)",
        keywords: &["week", "view", "周", "周视图"],
        empty_score: 51,
        action: || PaletteAction::SwitchView("week".to_owned()),
    },
    ActionDef {
        id: "action:view-day",
        title: "Switch to Day View",
        subtitle: "View single-day timeline (Ctrl+3)",
        keywords: &["day", "view", "日", "日视图"],
        empty_score: 50,
        action: || PaletteAction::SwitchView("day".to_owned()),
    },
    ActionDef {
        id: "action:view-agenda",
        title: "Switch to Agenda View",
        subtitle: "View chronological list (Ctrl+4)",
        keywords: &["agenda", "list", "schedule", "日程", "列表"],
        empty_score: 49,
        action: || PaletteAction::SwitchView("agenda".to_owned()),
    },
    ActionDef {
        id: "action:view-year",
        title: "Switch to Year View",
        subtitle: "View annual heatmap (Ctrl+5)",
        keywords: &["year", "heatmap", "年", "年视图"],
        empty_score: 48,
        action: || PaletteAction::SwitchView("year".to_owned()),
    },
];

/// Builds a deterministically ranked list (up to 20 items) of quick-add proposals, all-time
/// events, built-in actions, and calendar visibility toggles for the Spotlight command palette.
#[must_use]
pub fn build_palette_items(
    query: &str,
    store: &CalendarStore,
    zone: Tz,
    today: NaiveDate,
    use_24h: bool,
) -> Vec<PaletteItem> {
    let trimmed = query.trim();
    let q_low = trimmed.to_lowercase();
    let mut items = Vec::new();

    if !trimmed.is_empty() {
        let default_calendar = store
            .collections()
            .iter()
            .find(|c| !c.read_only && c.visible)
            .or_else(|| store.collections().iter().find(|c| !c.read_only))
            .or_else(|| store.collections().first())
            .map(|c| c.id.clone())
            .unwrap_or_else(|| CalendarId::slugify("work"));
        let ctx = QuickAddContext {
            now: today.and_time(NaiveTime::from_hms_opt(9, 0, 0).unwrap_or(NaiveTime::MIN)),
            zone,
            calendars: store.collections(),
            default_calendar,
            default_duration: Duration::minutes(60),
        };
        if let Ok(preview) = QuickAddPreview::parse(trimmed, &ctx) {
            let has_temporal = preview.tokens.iter().any(|t| {
                matches!(
                    t.kind,
                    QuickAddTokenKind::Date | QuickAddTokenKind::Time | QuickAddTokenKind::AllDay
                )
            });
            let span = preview.timing.in_zone(zone);
            let cal_name = store
                .collection(&preview.calendar_id)
                .map_or(preview.calendar_id.as_str(), |c| c.display_name.as_str());
            let mut subtitle = format!("{} · {cal_name}", format_palette_span(&span, use_24h));
            if let Some(ref loc) = preview.location {
                subtitle.push_str(&format!(" · @{loc}"));
            }
            items.push(PaletteItem {
                id: format!("quick-add:{q_low}"),
                category: "quick-add",
                title: format!("Quick Add: {}", preview.title),
                subtitle,
                action: PaletteAction::QuickAdd {
                    raw_text: trimmed.to_owned(),
                },
                score: if has_temporal { 110 } else { 45 },
            });
        }
    }

    if q_low.is_empty() {
        let mut upcoming: Vec<_> = store
            .events()
            .iter()
            .filter_map(|ev| {
                let span = ev.timing.in_zone(zone);
                let date = span.first_day();
                (date >= today).then_some((date, span, ev))
            })
            .collect();
        upcoming.sort_by_key(|(date, span, ev)| {
            (*date, span.start_utc(zone), ev.summary.to_lowercase())
        });
        for (idx, (date, span, ev)) in upcoming.into_iter().take(5).enumerate() {
            let key = ev.recurrence_id.unwrap_or_else(|| ev.timing.key());
            let cal_name = store
                .collection(&ev.calendar_id)
                .map_or(ev.calendar_id.as_str(), |c| c.display_name.as_str());
            let score = 90 - i32::try_from(idx).unwrap_or(5);
            items.push(PaletteItem {
                id: format!("event:{}:{}", ev.uid, span.start_utc(zone).timestamp()),
                category: "event",
                title: ev.summary.clone(),
                subtitle: format!("{} · {cal_name}", format_palette_span(&span, use_24h)),
                action: PaletteAction::SelectEvent {
                    uid: ev.uid.clone(),
                    key,
                    date,
                },
                score,
            });
        }
    } else {
        for ev in store.events() {
            let score = score_event(ev, &q_low);
            if score == 0 {
                continue;
            }
            let span = ev.timing.in_zone(zone);
            let date = span.first_day();
            let key = ev.recurrence_id.unwrap_or_else(|| ev.timing.key());
            let cal_name = store
                .collection(&ev.calendar_id)
                .map_or(ev.calendar_id.as_str(), |c| c.display_name.as_str());
            let mut subtitle = format!("{} · {cal_name}", format_palette_span(&span, use_24h));
            if !ev.location.trim().is_empty() {
                subtitle.push_str(&format!(" · {}", ev.location.trim()));
            }
            items.push(PaletteItem {
                id: format!("event:{}:{}", ev.uid, span.start_utc(zone).timestamp()),
                category: "event",
                title: ev.summary.clone(),
                subtitle,
                action: PaletteAction::SelectEvent {
                    uid: ev.uid.clone(),
                    key,
                    date,
                },
                score,
            });
        }
    }

    for def in BUILTIN_ACTIONS {
        let score = if q_low.is_empty() {
            def.empty_score
        } else {
            score_action(def, &q_low)
        };
        if score == 0 {
            continue;
        }
        items.push(PaletteItem {
            id: def.id.to_owned(),
            category: "action",
            title: def.title.to_owned(),
            subtitle: def.subtitle.to_owned(),
            action: (def.action)(),
            score,
        });
    }

    for col in store.collections() {
        let score = if q_low.is_empty() {
            30
        } else {
            score_calendar(&col.display_name, col.id.as_str(), &q_low)
        };
        if score == 0 {
            continue;
        }
        let subtitle = if col.visible {
            "Visible · click to hide".to_owned()
        } else {
            "Hidden · click to show".to_owned()
        };
        items.push(PaletteItem {
            id: format!("calendar:{}", col.id),
            category: "calendar",
            title: format!("Toggle calendar: {}", col.display_name),
            subtitle,
            action: PaletteAction::ToggleCalendar(col.id.clone()),
            score,
        });
    }

    items.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    items.truncate(20);
    items
}

fn score_event(ev: &super::CalendarEvent, q_low: &str) -> i32 {
    let summary_low = ev.summary.to_lowercase();
    if summary_low == q_low {
        return 120;
    }
    if summary_low.starts_with(q_low) {
        return 100;
    }
    if summary_low.contains(q_low) {
        return 80;
    }
    let meta_hit = ev.location.to_lowercase().contains(q_low)
        || ev
            .categories
            .iter()
            .any(|c| c.to_lowercase().contains(q_low))
        || ev.attendees.iter().any(|p| {
            p.address.to_lowercase().contains(q_low)
                || p.common_name
                    .as_deref()
                    .is_some_and(|n| n.to_lowercase().contains(q_low))
        });
    if meta_hit {
        return 55;
    }
    if ev.description.to_lowercase().contains(q_low) {
        return 40;
    }
    0
}

fn score_action(def: &ActionDef, q_low: &str) -> i32 {
    let title_low = def.title.to_lowercase();
    if title_low == q_low {
        return 95;
    }
    if def.keywords.iter().any(|k| k.to_lowercase() == q_low) {
        return 94;
    }
    if title_low.starts_with(q_low)
        || def
            .keywords
            .iter()
            .any(|k| k.to_lowercase().starts_with(q_low))
    {
        return 90;
    }
    if title_low.contains(q_low)
        || def
            .keywords
            .iter()
            .any(|k| k.to_lowercase().contains(q_low))
        || def.subtitle.to_lowercase().contains(q_low)
    {
        return 70;
    }
    0
}

fn score_calendar(display_name: &str, id: &str, q_low: &str) -> i32 {
    let name_low = display_name.to_lowercase();
    let id_low = id.to_lowercase();
    if name_low == q_low || id_low == q_low {
        return 92;
    }
    if name_low.starts_with(q_low) || id_low.starts_with(q_low) {
        return 85;
    }
    if name_low.contains(q_low) || id_low.contains(q_low) {
        return 68;
    }
    0
}

fn format_palette_span(span: &OccurrenceSpan, use_24h: bool) -> String {
    match span {
        OccurrenceSpan::AllDay { start, .. } => format!("{} (all day)", start.format("%Y-%m-%d")),
        OccurrenceSpan::Timed { start, end } => {
            let s = start.naive_local();
            let e = end.naive_local();
            let fmt = if use_24h { "%H:%M" } else { "%-I:%M %p" };
            format!(
                "{} {}–{}",
                s.date().format("%Y-%m-%d"),
                s.time().format(fmt),
                e.time().format(fmt)
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        CalendarCollection, CalendarColor, CalendarEvent, EventTiming, PaletteRole,
    };
    use super::*;
    use chrono::NaiveDateTime;
    use std::str::FromStr;

    #[test]
    fn command_palette_ranks_all_time_events_quick_add_and_actions() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 13).expect("date");
        let far_date = today + Duration::days(180);
        let work_id = CalendarId::from_str("work").expect("cal");
        let wayland_id = CalendarId::from_str("wayland-oss").expect("cal");
        let far_ev = CalendarEvent::new(
            EventUid::from_str("audit-future@gds.dev").expect("uid"),
            work_id.clone(),
            "Annual Security Audit",
            EventTiming::zoned(
                chrono_tz::UTC,
                NaiveDateTime::new(far_date, NaiveTime::from_hms_opt(10, 0, 0).expect("t")),
                NaiveDateTime::new(far_date, NaiveTime::from_hms_opt(11, 0, 0).expect("t")),
            ),
        );
        let store = CalendarStore::new(
            vec![
                CalendarCollection::local(work_id, "Work", CalendarColor::from(PaletteRole::Blue)),
                CalendarCollection::local(
                    wayland_id.clone(),
                    "Wayland OSS",
                    CalendarColor::from(PaletteRole::Teal),
                ),
            ],
            vec![far_ev],
        );

        let ev_results =
            build_palette_items("Annual Security", &store, chrono_tz::UTC, today, true);
        assert!(
            matches!(
                ev_results.first().map(|i| &i.action),
                Some(PaletteAction::SelectEvent { uid, date, .. })
                    if uid.as_str() == "audit-future@gds.dev" && *date == far_date
            ),
            "expected far-future event ranked #1, got {ev_results:?}"
        );

        let sync_results = build_palette_items("sync", &store, chrono_tz::UTC, today, true);
        assert!(
            sync_results
                .iter()
                .any(|i| i.action == PaletteAction::SyncAll),
            "expected SyncAll action for 'sync', got {sync_results:?}"
        );

        let qa_results = build_palette_items(
            "Design Review tomorrow 15:00",
            &store,
            chrono_tz::UTC,
            today,
            true,
        );
        assert!(
            qa_results.iter().any(|i| matches!(
                &i.action,
                PaletteAction::QuickAdd { raw_text } if raw_text == "Design Review tomorrow 15:00"
            ) && i.score == 110),
            "expected QuickAdd score 110, got {qa_results:?}"
        );

        let cal_results = build_palette_items("Wayland", &store, chrono_tz::UTC, today, true);
        assert!(
            cal_results
                .iter()
                .any(|i| i.action == PaletteAction::ToggleCalendar(wayland_id.clone())),
            "expected ToggleCalendar(wayland-oss), got {cal_results:?}"
        );
    }
}
