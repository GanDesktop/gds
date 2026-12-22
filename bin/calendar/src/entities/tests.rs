use super::*;
use chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use std::path::PathBuf;
use std::str::FromStr;

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("bin/calendar/fixtures")
}

fn shanghai() -> Tz {
    "Asia/Shanghai".parse().unwrap()
}

fn dec(day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, day).unwrap()
}

#[test]
fn loads_bundled_december_2026_fixtures_cleanly_with_zero_warnings() {
    let repo = VdirRepository::new(fixtures_root().join("vdir"));
    let loaded = repo.load().unwrap();
    assert!(
        loaded.warnings.is_empty(),
        "bundled fixtures had warnings: {:?}",
        loaded.warnings
    );

    let store = loaded.store;
    let slugs: Vec<&str> = store.collections().iter().map(|c| c.id.as_str()).collect();
    assert_eq!(slugs, vec!["work", "wayland-oss", "personal", "holidays"]);
    assert!(
        store
            .collection(&CalendarId::from_str("holidays").unwrap())
            .unwrap()
            .read_only
    );
    assert!(
        !store
            .collection(&CalendarId::from_str("work").unwrap())
            .unwrap()
            .read_only
    );

    // Check December 2026 month grid (Monday start & Sunday start).
    let month_win = MonthGrid::window(dec(13), WeekStart::Monday);
    let occs = store.occurrences(month_win, shanghai());
    assert!(
        occs.len() > 40,
        "expected rich December 2026 schedule, got {}",
        occs.len()
    );

    let grid = MonthGrid::build(&occs, dec(13), WeekStart::Monday, dec(13));
    assert_eq!(grid.weeks.len(), 6);
    assert!(grid.weeks.iter().all(|w| w.days.len() == 7));
    // Week 51 (Dec 14-20) has multi-day "GDS 0.1 Release Sprint" spanning columns 0..5.
    let week51 = grid.weeks.iter().find(|w| w.iso_week == 51).unwrap();
    let sprint = week51
        .segments
        .iter()
        .find(|s| s.occurrence.event.summary == "GDS 0.1 Release Sprint")
        .unwrap();
    assert_eq!((sprint.start_column, sprint.column_span), (0, 5));

    // Dec 16 standup was moved to 11:00 CST via RECURRENCE-ID + EXDATE; Dec 25 is excluded.
    let dec16_standups: Vec<_> = occs
        .iter()
        .filter(|o| o.event.uid.as_str() == "gds-daily-standup@gds.dev" && o.span.covers(dec(16)))
        .collect();
    assert_eq!(dec16_standups.len(), 1);
    let OccurrenceSpan::Timed { start, .. } = dec16_standups[0].span else {
        panic!("expected timed standup");
    };
    assert_eq!((start.hour(), start.minute()), (11, 0));
    assert!(
        !occs
            .iter()
            .any(|o| o.event.uid.as_str() == "gds-daily-standup@gds.dev" && o.span.covers(dec(25)))
    );

    // Cross-timezone America/Los_Angeles (Dec 16 16:30 PST) lands on Dec 17 08:30 CST!
    let pacific = occs
        .iter()
        .find(|o| o.event.uid.as_str() == "us-pacific-maintainer-hours@wayland.freedesktop.org")
        .unwrap();
    let OccurrenceSpan::Timed { start: p_start, .. } = pacific.span else {
        panic!("expected timed");
    };
    assert_eq!(p_start.date_naive(), dec(17));
    assert_eq!((p_start.hour(), p_start.minute()), (8, 30));

    // Today (Dec 13) showcases overlapping meetings resolved into conflict-free sweep-line columns!
    let day = DayTimeline::build(&occs, dec(13), dec(13));
    assert!(day.column.blocks.len() >= 6);
    assert!(day.column.blocks.iter().any(|b| b.column_count >= 2));
    // Verify no two blocks in the same column ever overlap in time.
    for (i, a) in day.column.blocks.iter().enumerate() {
        assert!(a.column_index < a.column_count);
        for b in &day.column.blocks[i + 1..] {
            if a.column_index == b.column_index {
                assert!(
                    a.end_minute <= b.start_minute || b.end_minute <= a.start_minute,
                    "visual overlap in column {}: {:?} vs {:?}",
                    a.column_index,
                    a.occurrence.event.summary,
                    b.occurrence.event.summary
                );
            }
        }
    }
    assert!(day.summary.scheduled_minutes > 0);
    assert!(!day.summary.free_blocks.is_empty());

    // Standalone iTIP invitation fixture parses cleanly and awaits Atlas's reply.
    let wayland_cal = CalendarId::from_str("wayland-oss").unwrap();
    let invite_doc = repo
        .read_ics_file(
            &fixtures_root().join("invitations/wayland-xdg-review.ics"),
            &wayland_cal,
        )
        .unwrap();
    assert_eq!(invite_doc.method, Some(ItipMethod::Request));
    assert_eq!(invite_doc.events.len(), 1);
    assert!(invite_doc.events[0].awaits_reply_from("atlas@gds.dev"));
}

#[test]
fn seeds_vdir_persists_edits_splits_series_and_handles_rsvp() {
    let temp = tempfile::tempdir().unwrap();
    let mut repo = VdirRepository::new(temp.path());

    let seeded = repo.seed_from(&fixtures_root().join("vdir")).unwrap();
    assert!(matches!(seeded, SeedOutcome::Seeded { collections: 4, .. }));
    assert_eq!(
        repo.seed_from(&fixtures_root().join("vdir")).unwrap(),
        SeedOutcome::AlreadyPopulated
    );

    let mut store = repo.load().unwrap().store;
    let work = CalendarId::from_str("work").unwrap();
    let holidays = CalendarId::from_str("holidays").unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 4, 0, 0).unwrap();

    // Read-only collection rejects creation.
    let mut bad_draft = EventDraft::new(
        holidays,
        EventTiming::AllDay {
            start: dec(20),
            end_exclusive: dec(21),
        },
    );
    bad_draft.summary = "Should fail".to_owned();
    assert!(matches!(
        store.create(bad_draft, EventUid::generate(), now),
        Err(StoreError::ReadOnlyCalendar(_))
    ));

    // Edit single occurrence of recurring standup on Dec 15 (splits via EXDATE + RECURRENCE-ID).
    let standup_uid = EventUid::from_str("gds-daily-standup@gds.dev").unwrap();
    let dec15_key = EventTiming::zoned(
        shanghai(),
        NaiveDateTime::new(dec(15), NaiveTime::from_hms_opt(9, 30, 0).unwrap()),
        NaiveDateTime::new(dec(15), NaiveTime::from_hms_opt(9, 50, 0).unwrap()),
    )
    .key();
    let mut split_draft = EventDraft::new(
        work.clone(),
        EventTiming::zoned(
            shanghai(),
            NaiveDateTime::new(dec(15), NaiveTime::from_hms_opt(10, 0, 0).unwrap()),
            NaiveDateTime::new(dec(15), NaiveTime::from_hms_opt(10, 30, 0).unwrap()),
        ),
    );
    split_draft.summary = "Standup Dec 15 Extended".to_owned();
    let changes = store
        .edit(
            &standup_uid,
            split_draft,
            EditScope::Occurrence(dec15_key),
            now,
        )
        .unwrap();
    repo.persist(&store, &changes).unwrap();

    // Original filename `gds-daily-standup.ics` was preserved on update (no duplicate file created).
    assert!(temp.path().join("work/gds-daily-standup.ics").exists());

    // RSVP to the in-calendar invitation and persist.
    let invite_uid =
        EventUid::from_str("xdg-activation-rfc-invite@wayland.freedesktop.org").unwrap();
    let rsvp = store
        .respond(&invite_uid, None, "atlas@gds.dev", PartStat::Accepted, now)
        .unwrap();
    assert_eq!(rsvp.reply.method, Some(ItipMethod::Reply));
    repo.persist(&store, &rsvp.changes).unwrap();

    // Reload from disk in a brand-new repository and verify persistence.
    let reloaded = VdirRepository::new(temp.path()).load().unwrap().store;
    let override_ev = reloaded.find(&standup_uid, Some(dec15_key)).unwrap();
    assert_eq!(override_ev.summary, "Standup Dec 15 Extended");
    let accepted_inv = reloaded.find(&invite_uid, None).unwrap();
    assert_eq!(
        accepted_inv.attendee("atlas@gds.dev").unwrap().partstat,
        PartStat::Accepted
    );

    // Delete single occurrence of standup on Dec 14 adds EXDATE and persists.
    let mut store2 = reloaded;
    let dec14_key = EventTiming::zoned(
        shanghai(),
        NaiveDateTime::new(dec(14), NaiveTime::from_hms_opt(9, 30, 0).unwrap()),
        NaiveDateTime::new(dec(14), NaiveTime::from_hms_opt(9, 50, 0).unwrap()),
    )
    .key();
    let del_changes = store2
        .delete(&standup_uid, EditScope::Occurrence(dec14_key), now)
        .unwrap();
    repo.persist(&store2, &del_changes).unwrap();
    let occs = store2.occurrences(DateWindow::single_day(dec(14)), shanghai());
    assert!(!occs.iter().any(|o| o.event.uid == standup_uid));
}

#[test]
fn quick_add_parses_english_and_chinese_examples_with_valid_token_ranges() {
    let calendars = vec![
        CalendarCollection::local(
            CalendarId::from_str("work").unwrap(),
            "Work",
            CalendarColor::from(PaletteRole::Blue),
        ),
        CalendarCollection::local(
            CalendarId::from_str("wayland-oss").unwrap(),
            "Wayland OSS",
            CalendarColor::from(PaletteRole::Teal),
        ),
        CalendarCollection::local(
            CalendarId::from_str("personal").unwrap(),
            "Personal",
            CalendarColor::from(PaletteRole::Green),
        ),
    ];
    let ctx = QuickAddContext {
        now: NaiveDateTime::new(dec(13), NaiveTime::from_hms_opt(10, 15, 0).unwrap()),
        zone: shanghai(),
        calendars: &calendars,
        default_calendar: CalendarId::from_str("work").unwrap(),
        default_duration: Duration::hours(1),
    };

    // 1. English full example
    let s1 = "Wayland Compositor Sync tomorrow 14:00-15:30 @Matrix #wayland !15m";
    let p1 = QuickAddPreview::parse(s1, &ctx).unwrap();
    assert_eq!(p1.title, "Wayland Compositor Sync");
    assert_eq!(p1.calendar_id.as_str(), "wayland-oss");
    assert_eq!(p1.location.as_deref(), Some("Matrix"));
    assert_eq!(p1.reminder, Some(AlarmTrigger::before_start(15)));
    let OccurrenceSpan::Timed { start, end } = p1.timing.in_zone(shanghai()) else {
        panic!("expected timed");
    };
    assert_eq!(start.date_naive(), dec(14));
    assert_eq!((start.hour(), start.minute()), (14, 0));
    assert_eq!((end.hour(), end.minute()), (15, 30));
    for tok in &p1.tokens {
        assert!(s1.get(tok.range.clone()).is_some());
    }

    // 2. ISO date + duration
    let p2 = QuickAddPreview::parse("2026-12-18 09:30 Release Triage 45m #work", &ctx).unwrap();
    assert_eq!(p2.title, "Release Triage");
    assert_eq!(p2.timing.duration(), Duration::minutes(45));
    assert_eq!(p2.timing.in_zone(shanghai()).first_day(), dec(18));

    // 3. Simplified Chinese
    let s3 = "明天 10:00-11:30 日历设计评审 @会议室A #work !10m";
    let p3 = QuickAddPreview::parse(s3, &ctx).unwrap();
    assert_eq!(p3.title, "日历设计评审");
    assert_eq!(p3.location.as_deref(), Some("会议室A"));
    assert_eq!(p3.reminder, Some(AlarmTrigger::before_start(10)));
    assert_eq!(p3.timing.in_zone(shanghai()).first_day(), dec(14));
    for tok in &p3.tokens {
        assert!(s3.get(tok.range.clone()).is_some());
    }

    // 4. All-day weekday
    let p4 = QuickAddPreview::parse("Team Retreat Fri all-day #personal", &ctx).unwrap();
    assert_eq!(p4.title, "Team Retreat");
    assert_eq!(p4.calendar_id.as_str(), "personal");
    assert_eq!(
        p4.timing,
        EventTiming::AllDay {
            start: dec(18),
            end_exclusive: dec(19)
        }
    );
    assert!(p4.into_draft().validate().is_ok());
}

#[test]
fn reminder_scheduler_handles_dismiss_snooze_and_clock_jumps() {
    let mut ev = CalendarEvent::new(
        EventUid::from_str("rem-sync@gds.dev").unwrap(),
        CalendarId::from_str("work").unwrap(),
        "Sync",
        EventTiming::zoned(
            shanghai(),
            NaiveDateTime::new(dec(13), NaiveTime::from_hms_opt(14, 0, 0).unwrap()),
            NaiveDateTime::new(dec(13), NaiveTime::from_hms_opt(15, 0, 0).unwrap()),
        ),
    );
    ev.alarms = vec![AlarmTrigger::before_start(15)]; // fires at 13:45 CST = 05:45 UTC
    let occs = EventOccurrence::expand(
        &[std::sync::Arc::new(ev)],
        DateWindow::single_day(dec(13)),
        shanghai(),
    );

    let mut sched = ReminderScheduler::new(ReminderConfig::default());
    let t_before = Utc.with_ymd_and_hms(2026, 12, 13, 5, 30, 0).unwrap();
    let plan1 = sched.evaluate(&occs, shanghai(), t_before);
    assert_eq!(plan1.clock, ClockCheck::FirstRun);
    assert!(plan1.due.is_empty());
    assert_eq!(plan1.upcoming.len(), 1);
    let key = plan1.upcoming[0].key.clone();
    assert!(
        key.notification_id()
            .starts_with("gds-calendar:rem-sync@gds.dev:")
    );

    // Simulate laptop sleep across 3 hours (05:30 UTC -> 08:30 UTC): JumpedForward catches up the missed 05:45 alarm!
    let t_after_sleep = Utc.with_ymd_and_hms(2026, 12, 13, 8, 30, 0).unwrap();
    let plan2 = sched.evaluate(&occs, shanghai(), t_after_sleep);
    assert!(matches!(plan2.clock, ClockCheck::JumpedForward(_)));
    assert_eq!(plan2.due.len(), 1);

    // Snooze for 15 minutes
    let snooze_until = t_after_sleep + Duration::minutes(15);
    sched.snooze(&key, snooze_until);
    let plan3 = sched.evaluate(&occs, shanghai(), t_after_sleep + Duration::minutes(5));
    assert!(plan3.due.is_empty());
    assert_eq!(plan3.upcoming.len(), 1);
    assert_eq!(plan3.next_wakeup, Some(snooze_until));

    // Snooze matures -> due again; then dismiss -> gone.
    let plan4 = sched.evaluate(&occs, shanghai(), snooze_until);
    assert_eq!(plan4.due.len(), 1);
    sched.dismiss(&key);
    let plan5 = sched.evaluate(&occs, shanghai(), snooze_until + Duration::minutes(1));
    assert!(plan5.due.is_empty());
    assert!(plan5.upcoming.is_empty());
}

#[test]
fn week_timeline_agenda_and_search_cover_filters_and_adjacent_slots() {
    let work = CalendarId::from_str("work").unwrap();
    let mut e1 = CalendarEvent::new(
        EventUid::from_str("slot-a@gds.dev").unwrap(),
        work.clone(),
        "Morning Focus",
        EventTiming::zoned(
            shanghai(),
            NaiveDateTime::new(dec(14), NaiveTime::from_hms_opt(9, 0, 0).unwrap()),
            NaiveDateTime::new(dec(14), NaiveTime::from_hms_opt(9, 30, 0).unwrap()),
        ),
    );
    e1.categories = vec!["focus".to_owned()];
    let e2 = CalendarEvent::new(
        EventUid::from_str("slot-b@gds.dev").unwrap(),
        work.clone(),
        "Adjacent Standup",
        EventTiming::zoned(
            shanghai(),
            NaiveDateTime::new(dec(14), NaiveTime::from_hms_opt(9, 30, 0).unwrap()),
            NaiveDateTime::new(dec(14), NaiveTime::from_hms_opt(10, 0, 0).unwrap()),
        ),
    );
    let store = CalendarStore::new(
        vec![CalendarCollection::local(
            work,
            "Work",
            CalendarColor::from(PaletteRole::Blue),
        )],
        vec![e1, e2],
    );
    let win = WeekTimeline::window(dec(14), WeekStart::Monday);
    let occs = store.occurrences(win, shanghai());
    let week = WeekTimeline::build(&occs, dec(14), WeekStart::Monday, dec(13));
    assert_eq!(week.iso_week, 51);
    assert_eq!(week.days[0].blocks.len(), 2);
    // Back-to-back events (09:00-09:30 and 09:30-10:00) do NOT split into 2 columns!
    assert_eq!(week.days[0].blocks[0].column_count, 1);
    assert_eq!(week.days[0].blocks[1].column_count, 1);

    let agenda = AgendaGroup::build(&occs, win, dec(13));
    assert_eq!(agenda.len(), 1);
    assert_eq!(agenda[0].items.len(), 2);

    let hits = store.search(
        &EventQuery {
            text: "focus".to_owned(),
            categories: vec!["focus".to_owned()],
            ..EventQuery::default()
        },
        shanghai(),
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].event.summary, "Morning Focus");
}

#[test]
fn this_and_following_truncates_old_series_and_starts_new_series() {
    let work = CalendarId::from_str("work").unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 4, 0, 0).unwrap();
    let mut store = CalendarStore::new(
        vec![CalendarCollection::local(
            work.clone(),
            "Work",
            CalendarColor::from(PaletteRole::Blue),
        )],
        Vec::new(),
    );

    let mut draft = EventDraft::new(
        work.clone(),
        EventTiming::zoned(
            shanghai(),
            NaiveDateTime::new(dec(14), NaiveTime::from_hms_opt(10, 0, 0).unwrap()),
            NaiveDateTime::new(dec(14), NaiveTime::from_hms_opt(10, 30, 0).unwrap()),
        ),
    );
    draft.summary = "Daily Check-in".to_owned();
    draft.repeat = RepeatPreset::Daily;
    let uid = EventUid::from_str("daily-checkin@gds.dev").unwrap();
    let created = store.create(draft, uid.clone(), now).unwrap();
    assert!(!created.is_empty());

    // Split from Dec 16 onward into an 11:00 series.
    let dec16_key = EventTiming::zoned(
        shanghai(),
        NaiveDateTime::new(dec(16), NaiveTime::from_hms_opt(10, 0, 0).unwrap()),
        NaiveDateTime::new(dec(16), NaiveTime::from_hms_opt(10, 30, 0).unwrap()),
    )
    .key();
    let mut next_draft = EventDraft::new(
        work,
        EventTiming::zoned(
            shanghai(),
            NaiveDateTime::new(dec(16), NaiveTime::from_hms_opt(11, 0, 0).unwrap()),
            NaiveDateTime::new(dec(16), NaiveTime::from_hms_opt(11, 30, 0).unwrap()),
        ),
    );
    next_draft.summary = "Daily Check-in (Late)".to_owned();
    next_draft.repeat = RepeatPreset::Daily;
    let split = store
        .edit(
            &uid,
            next_draft,
            EditScope::ThisAndFollowing(dec16_key),
            now,
        )
        .unwrap();
    assert_eq!(split.upserts.len(), 2);
    let new_uid = split
        .upserts
        .iter()
        .find(|r| r.uid != uid)
        .expect("ThisAndFollowing must create a new UID for the tail series")
        .uid
        .clone();
    let old_ics = store.export_resource(&uid).unwrap().to_ics();
    let new_ics = store.export_resource(&new_uid).unwrap().to_ics();
    assert!(
        old_ics.contains("UNTIL="),
        "truncated master must emit UNTIL= bound, got:\n{old_ics}"
    );
    assert!(
        !old_ics.to_ascii_uppercase().contains("THISANDFUTURE")
            && !new_ics.to_ascii_uppercase().contains("THISANDFUTURE"),
        "ThisAndFollowing must never emit RANGE=THISANDFUTURE"
    );

    let occs = store.occurrences(DateWindow::new(dec(14), dec(19)), shanghai());
    assert_eq!(occs.len(), 5);
    assert_eq!(occs[0].event.summary, "Daily Check-in");
    assert_eq!(occs[1].event.summary, "Daily Check-in");
    assert_eq!(occs[2].event.summary, "Daily Check-in (Late)");
    assert_eq!(occs[4].event.summary, "Daily Check-in (Late)");
}

#[test]
fn sunday_week_start_import_export_and_clock_rollback_behave_cleanly() {
    let grid = MonthGrid::build(&[], dec(13), WeekStart::Sunday, dec(13));
    assert_eq!(grid.weeks.len(), 6);
    assert_eq!(WeekStart::Sunday.weekdays()[0], chrono::Weekday::Sun);
    assert_eq!(
        grid.weeks[0].days[0].date,
        NaiveDate::from_ymd_opt(2026, 11, 29).unwrap()
    );

    let temp = tempfile::tempdir().unwrap();
    let repo = VdirRepository::new(temp.path());
    let custom_id = CalendarId::slugify("Design Team!");
    assert_eq!(custom_id.as_str(), "design-team");
    let col = CalendarCollection::local(
        custom_id.clone(),
        "Design Team",
        CalendarColor::from(PaletteRole::Purple),
    );
    assert_eq!(col.color.role.name(), "purple");
    repo.save_collection(&col).unwrap();

    let mut store = repo.load().unwrap().store;
    assert_eq!(store.collections().len(), 1);
    let invite = repo
        .read_ics_file(
            &fixtures_root().join("invitations/wayland-xdg-review.ics"),
            &custom_id,
        )
        .unwrap();
    let imported = store.import(invite, &custom_id).unwrap();
    assert_eq!(imported.upserts.len(), 1);
    assert_eq!(store.event_count(&custom_id), 1);

    let exported_path = temp.path().join("export.ics");
    let exported_doc = store.export_collection(&custom_id);
    repo.write_ics_file(&exported_path, &exported_doc).unwrap();
    let reparsed = repo.read_ics_file(&exported_path, &custom_id).unwrap();
    assert_eq!(reparsed.events.len(), 1);

    assert!(store.set_visible(&custom_id, false));
    assert!(
        store
            .occurrences(DateWindow::new(dec(1), dec(31)), shanghai())
            .is_empty()
    );
    assert_eq!(
        store
            .all_occurrences(DateWindow::new(dec(1), dec(31)), shanghai())
            .len(),
        1
    );

    // Backward clock jump clears `Notified` so a future alarm fires again at the corrected time.
    let occs = store.all_occurrences(DateWindow::new(dec(14), dec(17)), shanghai());
    let mut sched = ReminderScheduler::default();
    let fire_time = Utc.with_ymd_and_hms(2026, 12, 15, 8, 45, 0).unwrap();
    let plan_due = sched.evaluate(&occs, shanghai(), fire_time);
    assert_eq!(plan_due.due.len(), 1);
    let key = plan_due.due[0].key.clone();
    sched.mark_notified(&key);
    assert_eq!(sched.state(&key), Some(ReminderState::Notified));
    let plan_back = sched.evaluate(&occs, shanghai(), fire_time - Duration::minutes(30));
    assert!(matches!(plan_back.clock, ClockCheck::JumpedBackward(_)));
    assert_eq!(plan_back.upcoming.len(), 1);
    assert_eq!(sched.state(&key), None);
}

#[test]
fn status_bar_snapshot_covers_all_four_waybar_classes_and_json_contract() {
    let repo = VdirRepository::new(fixtures_root().join("vdir"));
    let store = repo.load().unwrap().store;
    let occs = store.occurrences(DateWindow::single_day(dec(13)), shanghai());

    // 1. InProgress: 14:30 CST (06:30 UTC) during "GDS Calendar Architecture & Visual Critique" (14:00-15:30)
    let in_prog = StatusBarSnapshot::build(
        &occs,
        shanghai(),
        Utc.with_ymd_and_hms(2026, 12, 13, 6, 30, 0).unwrap(),
    );
    assert_eq!(in_prog.class, StatusBarClass::InProgress);
    assert_eq!(in_prog.alt, "in-progress");
    assert!(in_prog.percentage > 0 && in_prog.percentage < 100);
    let json_line = in_prog.to_json();
    assert!(!json_line.contains('\n'), "Waybar JSON must be single-line");
    let parsed: serde_json::Value = serde_json::from_str(&json_line).unwrap();
    assert_eq!(parsed["class"], "in-progress");

    // 2. Imminent: 09:20 CST (01:20 UTC), 10 minutes before 09:30 Sunday Morning Trail Run
    let imminent = StatusBarSnapshot::build(
        &occs,
        shanghai(),
        Utc.with_ymd_and_hms(2026, 12, 13, 1, 20, 0).unwrap(),
    );
    assert_eq!(imminent.class, StatusBarClass::Imminent);
    assert_eq!(imminent.alt, "imminent");
    assert!(imminent.text.contains("10m"));

    // 3. Upcoming: 08:00 CST (00:00 UTC), >15 minutes before first event
    let upcoming = StatusBarSnapshot::build(
        &occs,
        shanghai(),
        Utc.with_ymd_and_hms(2026, 12, 13, 0, 0, 0).unwrap(),
    );
    assert_eq!(upcoming.class, StatusBarClass::Upcoming);
    assert!(upcoming.text.starts_with("09:30 "));

    // 4. Clear: 21:30 CST (13:30 UTC), after all events on Dec 13 have ended
    let clear = StatusBarSnapshot::build(
        &occs,
        shanghai(),
        Utc.with_ymd_and_hms(2026, 12, 13, 13, 30, 0).unwrap(),
    );
    assert_eq!(clear.class, StatusBarClass::Clear);
    assert_eq!(clear.alt, "clear");
    assert_eq!(clear.percentage, 100);
}

#[test]
fn freebusy_roundtrips_and_suggests_conflict_free_meeting_slots() {
    let repo = VdirRepository::new(fixtures_root().join("vdir"));
    let store = repo.load().unwrap().store;
    let win = DateWindow::single_day(dec(13));
    let occs = store.occurrences(win, shanghai());
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 0, 0, 0).unwrap();

    let fb = FreeBusyReport::from_occurrences(&occs, win, shanghai(), now);
    assert!(!fb.periods.is_empty());
    assert!(fb.periods.iter().any(|p| p.kind == BusyType::BusyTentative));

    let ics = fb.to_ics();
    assert!(ics.contains("BEGIN:VFREEBUSY\r\n"));
    let parsed = FreeBusyReport::parse(ics.as_bytes()).unwrap();
    assert_eq!(parsed.periods, fb.periods);

    // Suggest 60-minute slots on Sunday Dec 13 with weekends allowed (09:00-18:00).
    let work_hours = WorkHours {
        start: NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
        end: NaiveTime::from_hms_opt(18, 0, 0).unwrap(),
        weekdays_only: false,
    };
    let slots = suggest_free_slots(&occs, win, shanghai(), Duration::minutes(60), work_hours);
    // Dec 13 is busy 09:30-10:30, 11:00-12:30, 14:00-16:00 -> free >=60m slots are 12:30-14:00 (90m) and 16:00-18:00 (120m)!
    assert_eq!(slots.len(), 2);
    assert_eq!((slots[0].start.hour(), slots[0].start.minute()), (12, 30));
    assert_eq!(slots[0].duration, Duration::minutes(90));
    assert_eq!((slots[1].start.hour(), slots[1].start.minute()), (16, 0));
    assert_eq!(slots[1].duration, Duration::minutes(120));
}

#[test]
fn vtodo_loads_from_fixtures_roundtrips_and_persists_atomically() {
    let bundled = TodoRepository::load_from_vdir(&fixtures_root().join("vdir")).unwrap();
    assert_eq!(bundled.len(), 3);
    assert!(
        bundled
            .iter()
            .any(|t| t.status == TodoStatus::InProcess && t.priority == 1)
    );
    assert!(
        bundled
            .iter()
            .any(|t| t.status == TodoStatus::Completed && t.percent_complete == 100)
    );

    let temp = tempfile::tempdir().unwrap();
    let work = CalendarId::from_str("work").unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 8, 0, 0).unwrap();
    let mut item = TodoItem::new(
        EventUid::from_str("todo-ship-wave2@gds.dev").unwrap(),
        work.clone(),
        "Ship Wave 2 CalDAV & VTODO engine",
    );
    item.description = "Verify loopback sync, status-bar JSON, and freebusy.".to_owned();
    item.priority = 2;
    item.due = Some(TodoDue::Date(dec(12))); // Yesterday -> overdue!
    item.categories = vec!["calendar".to_owned(), "wave2".to_owned()];
    assert!(item.is_overdue(now, shanghai()));

    let saved = TodoRepository::save_to_vdir(temp.path(), &item).unwrap();
    assert!(saved.exists());
    let loaded = TodoRepository::load_from_vdir(temp.path()).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].summary, item.summary);
    assert_eq!(loaded[0].due, item.due);
    assert_eq!(loaded[0].categories, item.categories);

    item.set_completed(true, now);
    assert!(!item.is_overdue(now, shanghai()));
    TodoRepository::save_to_vdir(temp.path(), &item).unwrap();
    let reloaded = TodoRepository::load_from_vdir(temp.path()).unwrap();
    assert_eq!(reloaded[0].status, TodoStatus::Completed);
    assert_eq!(reloaded[0].percent_complete, 100);

    TodoRepository::delete_from_vdir(temp.path(), &work, &item.uid).unwrap();
    assert!(
        TodoRepository::load_from_vdir(temp.path())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn year_overview_aggregates_12_months_heat_levels_and_summary() {
    let repo = VdirRepository::new(fixtures_root().join("vdir"));
    let store = repo.load().unwrap().store;
    let occs = store.occurrences(YearOverview::window(2026), shanghai());
    let overview = YearOverview::build(&occs, 2026, WeekStart::Monday, dec(13));

    assert_eq!(overview.year, 2026);
    assert_eq!(overview.months.len(), 12);
    assert!(overview.months.iter().all(|m| m.days.len() == 42));
    assert_eq!(overview.summary.busiest_month, Some(12));
    assert!(overview.summary.total_events > 40);
    assert!(overview.summary.scheduled_hours > 10.0);

    // Dec 13 (today) has 6 active events -> HeatLevel::Peak ("heat-peak")!
    let december = &overview.months[11];
    let today_cell = december
        .days
        .iter()
        .find(|d| d.in_month && d.date == dec(13))
        .unwrap();
    assert!(today_cell.is_today);
    assert!(today_cell.event_count >= 5);
    assert_eq!(today_cell.heat, HeatLevel::Peak);
    assert_eq!(today_cell.heat.as_css_class(), "heat-peak");
}

#[test]
fn vdir_optimistic_concurrency_detects_external_writer_before_clobbering() {
    let temp = tempfile::tempdir().unwrap();
    let mut repo = VdirRepository::new(temp.path());
    repo.seed_from(&fixtures_root().join("vdir")).unwrap();
    let mut store = repo.load().unwrap().store;

    let work = CalendarId::from_str("work").unwrap();
    let uid = EventUid::from_str("stylo-css-grid-perf@gds.dev").unwrap();
    let resource = ResourceRef {
        calendar_id: work.clone(),
        uid: uid.clone(),
    };
    assert!(repo.file_stamp(&resource).is_some());
    assert!(!repo.has_external_modification(&resource));

    // Simulate an external `vdirsyncer` / `khal` writer modifying the file on disk (different size).
    let file_path = temp.path().join("work/stylo-css-review.ics");
    let mut on_disk = std::fs::read_to_string(&file_path).unwrap();
    on_disk.push_str("\r\n");
    std::fs::write(&file_path, on_disk.as_bytes()).unwrap();

    assert!(repo.has_external_modification(&resource));

    // Attempting a checked persist refuses to clobber the external change!
    let mut draft = EventDraft::from_event(&store.find(&uid, None).unwrap());
    draft.summary = "Stylo Local Overwrite".to_owned();
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 10, 0, 0).unwrap();
    let changes = store.edit(&uid, draft, EditScope::Series, now).unwrap();
    let err = repo.persist_checked(&store, &changes).unwrap_err();
    assert!(matches!(err, VdirError::ExternalModification(m) if m.resource == resource));

    // Explicit `persist` updates the file AND refreshes the stored disk stamp cleanly.
    repo.persist(&store, &changes).unwrap();
    assert!(!repo.has_external_modification(&resource));
}

#[test]
fn vdir_update_preserves_non_uid_filename_and_rejects_stale_overwrite() {
    let temp = tempfile::tempdir().unwrap();
    let work_dir = temp.path().join("work");
    std::fs::create_dir_all(&work_dir).unwrap();
    std::fs::write(work_dir.join("displayname"), "Work\n").unwrap();
    std::fs::write(work_dir.join("color"), "#3B82F6\n").unwrap();

    // vdirsyncer often uses a server href filename that does NOT match the inner RFC 5545 UID.
    let custom_path = work_dir.join("vdirsyncer-href-42.ics");
    let raw_ics = concat!(
        "BEGIN:VCALENDAR\r\n",
        "VERSION:2.0\r\n",
        "PRODID:-//vdirsyncer//test//EN\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:completely-different-uid-99@example.org\r\n",
        "DTSTAMP:20261213T040000Z\r\n",
        "DTSTART:20261214T090000Z\r\n",
        "DTEND:20261214T100000Z\r\n",
        "SUMMARY:Original Title\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );
    std::fs::write(&custom_path, raw_ics.as_bytes()).unwrap();

    let mut repo = VdirRepository::new(temp.path());
    let mut store = repo.load().unwrap().store;
    let uid = EventUid::from_str("completely-different-uid-99@example.org").unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 5, 0, 0).unwrap();

    let mut draft = EventDraft::from_event(&store.find(&uid, None).unwrap());
    draft.summary = "Updated Title".to_owned();
    let changes = store.edit(&uid, draft, EditScope::Series, now).unwrap();
    repo.persist_checked(&store, &changes).unwrap();

    // Exactly one `.ics` file exists and it kept the original `vdirsyncer-href-42.ics` filename.
    let ics_files: Vec<String> = std::fs::read_dir(&work_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("ics"))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(ics_files, vec!["vdirsyncer-href-42.ics"]);
    assert!(
        std::fs::read_to_string(&custom_path)
            .unwrap()
            .contains("SUMMARY:Updated Title")
    );

    // Out-of-band external modification causes `persist_checked` to fail without clobbering disk.
    let external_payload = raw_ics.replace("Original Title", "External Writer Edit");
    std::fs::write(&custom_path, external_payload.as_bytes()).unwrap();
    let mut stale_draft = EventDraft::from_event(&store.find(&uid, None).unwrap());
    stale_draft.summary = "Stale Overwrite Attempt".to_owned();
    let stale_changes = store
        .edit(
            &uid,
            stale_draft,
            EditScope::Series,
            now + Duration::minutes(1),
        )
        .unwrap();
    assert!(matches!(
        repo.persist_checked(&store, &stale_changes),
        Err(VdirError::ExternalModification(_))
    ));
    assert!(
        std::fs::read_to_string(&custom_path)
            .unwrap()
            .contains("SUMMARY:External Writer Edit"),
        "rejected stale persist_checked must leave external disk contents intact"
    );
}

#[test]
fn calendar_color_clamps_lightness_at_render_time_without_mutating_vdir_color_file() {
    use crate::shared::palette::{clamp_oklch_lightness, oklch_lightness};

    let temp = tempfile::tempdir().unwrap();
    let pale_dir = temp.path().join("pale");
    let dark_dir = temp.path().join("dark");
    std::fs::create_dir_all(&pale_dir).unwrap();
    std::fs::create_dir_all(&dark_dir).unwrap();
    std::fs::write(pale_dir.join("displayname"), "Pale\n").unwrap();
    std::fs::write(pale_dir.join("color"), "#FFFFEE\n").unwrap();
    std::fs::write(dark_dir.join("displayname"), "Dark\n").unwrap();
    std::fs::write(dark_dir.join("color"), "#080C18\n").unwrap();

    let repo = VdirRepository::new(temp.path());
    let store = repo.load().unwrap().store;
    let pale = store
        .collection(&CalendarId::from_str("pale").unwrap())
        .unwrap();
    let dark = store
        .collection(&CalendarId::from_str("dark").unwrap())
        .unwrap();

    // Stored in-memory hex and on-disk `color` files stay exact and unmutated.
    assert_eq!(pale.color.hex, Rgb::from_str("#FFFFEE").unwrap());
    assert_eq!(dark.color.hex, Rgb::from_str("#080C18").unwrap());

    // Render-time OKLCH clamping enforces Light L <= 0.62 and Dark L >= 0.72.
    let (lr, lg, lb) =
        clamp_oklch_lightness(pale.color.hex.r, pale.color.hex.g, pale.color.hex.b, false);
    assert!(oklch_lightness(lr, lg, lb) <= 0.63);
    let (dr, dg, db) =
        clamp_oklch_lightness(dark.color.hex.r, dark.color.hex.g, dark.color.hex.b, true);
    assert!(oklch_lightness(dr, dg, db) >= 0.71);

    assert_eq!(
        std::fs::read_to_string(pale_dir.join("color")).unwrap(),
        "#FFFFEE\n"
    );
    assert_eq!(
        std::fs::read_to_string(dark_dir.join("color")).unwrap(),
        "#080C18\n"
    );
}

#[test]
fn timeline_scale_zoom_roundtrip_and_adaptive_sub_hour_ticks() {
    let default = TimelineScale::default();
    assert_eq!(default.px_per_hour, 64.0);
    assert_eq!(default.snap_minutes, 5);
    assert!(default.sub_hour_ticks().is_empty());
    assert_eq!(default.total_height_px(), 24.0 * 64.0);

    // Clamping bounds and zero-snap / non-finite sanitization.
    let low = TimelineScale::new(10.0, 0);
    assert_eq!(low.px_per_hour, TimelineScale::MIN_PX_PER_HOUR);
    assert_eq!(low.zoom_percent(), 50);
    assert_eq!(low.snap_minutes, 1);
    let high = TimelineScale::new(300.0, 15);
    assert_eq!(high.px_per_hour, TimelineScale::MAX_PX_PER_HOUR);
    assert_eq!(high.zoom_percent(), 250);
    assert_eq!(TimelineScale::new(f32::NAN, 5).px_per_hour, 64.0);

    assert_eq!(default.zoom_percent(), 100);
    assert_eq!(default.zoom_in().px_per_hour, 80.0);
    assert_eq!(default.zoom_in().zoom_percent(), 125);
    assert_eq!(default.zoom_out().px_per_hour, 48.0);
    assert_eq!(default.zoom_out().zoom_percent(), 75);
    assert_eq!(default.zoom_in().zoom_in().reset_zoom().px_per_hour, 64.0);

    // Sub-hour guide ticks scale adaptively instead of locking 30m lines at default zoom.
    assert_eq!(TimelineScale::new(64.0, 5).sub_hour_ticks(), &[] as &[u16]);
    assert_eq!(TimelineScale::new(83.9, 5).sub_hour_ticks(), &[] as &[u16]);
    assert_eq!(TimelineScale::new(96.0, 5).sub_hour_ticks(), &[15, 30, 45]);
    assert_eq!(
        TimelineScale::new(132.0, 5).sub_hour_ticks(),
        &[10, 20, 30, 40, 50]
    );

    // Roundtrip minute <-> pixel across zoom levels.
    for px in [32.0_f32, 64.0, 96.0, 132.0, 160.0] {
        let scale = TimelineScale::new(px, 5);
        for min in [0_u16, 7, 15, 30, 47, 600, 612, 1435, 1440] {
            let y = scale.minute_to_px(min);
            assert_eq!(scale.px_to_minute(y), i32::from(min));
        }
    }
}

#[test]
fn flexible_reschedule_supports_5m_1m_snap_and_preserves_short_events() {
    let work = CalendarId::from_str("work").unwrap();
    let short_ev = CalendarEvent::new(
        EventUid::from_str("micro-5m@gds.dev").unwrap(),
        work.clone(),
        "Quick Ping",
        EventTiming::zoned(
            shanghai(),
            NaiveDateTime::new(dec(14), NaiveTime::from_hms_opt(10, 7, 0).unwrap()),
            NaiveDateTime::new(dec(14), NaiveTime::from_hms_opt(10, 12, 0).unwrap()),
        ),
    );
    let occs = EventOccurrence::expand(
        &[std::sync::Arc::new(short_ev)],
        DateWindow::single_day(dec(14)),
        shanghai(),
    );
    assert_eq!(occs[0].event.timing.duration(), Duration::minutes(5));

    // Default 5-min drag-move: 11:13 -> 11:15, duration preserved as 5 minutes (not inflated to 15/30).
    let moved_5m = plan_drag_move(
        &occs[0],
        MoveTarget::snapped(dec(14), 11 * 60 + 13),
        shanghai(),
        DragScopeChoice::SingleOccurrence,
    );
    assert_eq!(moved_5m.draft.timing.duration(), Duration::minutes(5));
    let OccurrenceSpan::Timed { start, end } = moved_5m.preview_span else {
        panic!("expected timed");
    };
    assert_eq!((start.hour(), start.minute()), (11, 15));
    assert_eq!((end.hour(), end.minute()), (11, 20));

    // Exact 1-min (Alt) drag-move: 11:13 -> 11:13, duration preserved as 5 minutes.
    let moved_1m = plan_drag_move(
        &occs[0],
        MoveTarget::with_snap(dec(14), 11 * 60 + 13, EXACT_SNAP_MINUTES),
        shanghai(),
        DragScopeChoice::SingleOccurrence,
    );
    assert_eq!(moved_1m.draft.timing.duration(), Duration::minutes(5));
    let OccurrenceSpan::Timed { start, end } = moved_1m.preview_span else {
        panic!("expected timed");
    };
    assert_eq!((start.hour(), start.minute()), (11, 13));
    assert_eq!((end.hour(), end.minute()), (11, 18));

    // Exact 1-min cell move preserves 5-minute duration.
    let cell_moved = plan_cell_move(
        &occs[0],
        dec(15),
        shanghai(),
        DragScopeChoice::SingleOccurrence,
    );
    assert_eq!(cell_moved.draft.timing.duration(), Duration::minutes(5));

    // Resize: default 5m snap enforces 5m min; exact 1m snap allows shrinking below 5m.
    let resized_5m = plan_duration_resize(
        &occs[0],
        ResizeTarget::with_snap(10 * 60 + 23, DEFAULT_SNAP_MINUTES),
        shanghai(),
        DragScopeChoice::SingleOccurrence,
    );
    assert_eq!(resized_5m.draft.timing.duration(), Duration::minutes(18)); // 10:07 -> 10:25

    let resized_1m = plan_duration_resize(
        &occs[0],
        ResizeTarget::with_snap(10 * 60 + 9, EXACT_SNAP_MINUTES),
        shanghai(),
        DragScopeChoice::SingleOccurrence,
    );
    assert_eq!(resized_1m.draft.timing.duration(), Duration::minutes(2)); // 10:07 -> 10:09
}

#[test]
fn plan_drag_create_handles_click_downward_upward_and_eod_clamp() {
    let zone = shanghai();
    let d = dec(14);

    // (a) Single click at 10:07 with 5m snap -> 10:05..10:35 (default 30m duration).
    let click_5m = plan_drag_create(d, 10 * 60 + 7, 10 * 60 + 7, false, 5, 30, zone);
    assert_eq!((click_5m.start_minute, click_5m.end_minute), (605, 635));
    assert_eq!(click_5m.timing.duration(), Duration::minutes(30));

    // (a2) Single click at 10:07 with 1m exact snap -> 10:07..10:37.
    let click_1m = plan_drag_create(d, 10 * 60 + 7, 10 * 60 + 7, false, 1, 30, zone);
    assert_eq!((click_1m.start_minute, click_1m.end_minute), (607, 637));

    // (b) Downward drag 10:05..10:20 -> 15m event.
    let down = plan_drag_create(d, 10 * 60 + 4, 10 * 60 + 21, true, 5, 30, zone);
    assert_eq!((down.start_minute, down.end_minute), (605, 620));
    assert_eq!(down.timing.duration(), Duration::minutes(15));

    // (c) Upward drag 11:10..10:50 -> normalized 10:50..11:10 (20m).
    let up = plan_drag_create(d, 11 * 60 + 10, 10 * 60 + 50, true, 5, 30, zone);
    assert_eq!((up.start_minute, up.end_minute), (650, 670));
    assert_eq!(up.timing.duration(), Duration::minutes(20));

    // (d) End-of-day clamping to 24:00 (next day 00:00).
    let eod = plan_drag_create(d, 23 * 60 + 50, 23 * 60 + 50, false, 5, 30, zone);
    assert_eq!((eod.start_minute, eod.end_minute), (1430, 1440));
    let OccurrenceSpan::Timed { start, end } = eod.timing.in_zone(zone) else {
        panic!("expected timed");
    };
    assert_eq!(start.date_naive(), dec(14));
    assert_eq!(end.date_naive(), dec(15));
    assert_eq!((end.hour(), end.minute()), (0, 0));
}
