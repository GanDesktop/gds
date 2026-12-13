use super::super::model::{
    CalendarEvent, CalendarId, EventTiming, EventUid, OccurrenceSpan, RecurrenceRule,
    RecurrenceSpec,
};
use super::*;
use chrono::{NaiveDate, NaiveDateTime, Timelike};
use chrono_tz::Tz;
use std::str::FromStr;
use std::sync::Arc;

fn cal_id() -> CalendarId {
    CalendarId::from_str("work").unwrap()
}

#[test]
fn expands_rrule_with_exdate_and_recurrence_id_override() {
    let shanghai: Tz = "Asia/Shanghai".parse().unwrap();
    let dt = |s| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap();

    let mut master = CalendarEvent::new(
        EventUid::from_str("standup@gds.dev").unwrap(),
        cal_id(),
        "Standup",
        EventTiming::zoned(
            shanghai,
            dt("2026-12-14 09:30:00"),
            dt("2026-12-14 09:50:00"),
        ),
    );
    let dec16_key = EventTiming::zoned(
        shanghai,
        dt("2026-12-16 09:30:00"),
        dt("2026-12-16 09:50:00"),
    )
    .key();
    let dec18_key = EventTiming::zoned(
        shanghai,
        dt("2026-12-18 09:30:00"),
        dt("2026-12-18 09:50:00"),
    )
    .key();
    master.recurrence = Some(RecurrenceSpec {
        rule: Some(RecurrenceRule::from_str("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR").unwrap()),
        rdates: Vec::new(),
        exdates: vec![dec18_key],
    });

    let mut moved = CalendarEvent::new(
        EventUid::from_str("standup@gds.dev").unwrap(),
        cal_id(),
        "Standup (Moved)",
        EventTiming::zoned(
            shanghai,
            dt("2026-12-16 11:00:00"),
            dt("2026-12-16 11:30:00"),
        ),
    );
    moved.recurrence_id = Some(dec16_key);

    let window = DateWindow::new(
        NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
        NaiveDate::from_ymd_opt(2026, 12, 19).unwrap(),
    );
    let occs = EventOccurrence::expand(&[Arc::new(master), Arc::new(moved)], window, shanghai);
    // Mon 14, Tue 15, Wed 16 (moved), Thu 17; Fri 18 excluded.
    assert_eq!(occs.len(), 4);
    assert_eq!(occs[2].event.summary, "Standup (Moved)");
    let OccurrenceSpan::Timed { start, .. } = occs[2].span else {
        panic!("expected timed");
    };
    assert_eq!((start.hour(), start.minute()), (11, 0));
}

#[test]
fn preserves_wall_clock_time_across_dst_spring_forward() {
    // America/New_York springs forward on Sunday 2026-03-08 (EST -05:00 -> EDT -04:00).
    let ny: Tz = "America/New_York".parse().unwrap();
    let utc: Tz = "UTC".parse().unwrap();
    let dt = |s| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap();

    let mut ev = CalendarEvent::new(
        EventUid::from_str("ny-weekly@test").unwrap(),
        cal_id(),
        "Monday 09:00 NY",
        EventTiming::zoned(ny, dt("2026-03-02 09:00:00"), dt("2026-03-02 10:00:00")),
    );
    ev.recurrence = Some(RecurrenceSpec {
        rule: Some(RecurrenceRule::from_str("FREQ=WEEKLY;COUNT=2").unwrap()),
        rdates: Vec::new(),
        exdates: Vec::new(),
    });

    let window = DateWindow::new(
        NaiveDate::from_ymd_opt(2026, 3, 1).unwrap(),
        NaiveDate::from_ymd_opt(2026, 3, 15).unwrap(),
    );
    let occs_ny = EventOccurrence::expand(&[Arc::new(ev.clone())], window, ny);
    assert_eq!(occs_ny.len(), 2);
    for occ in &occs_ny {
        let OccurrenceSpan::Timed { start, .. } = occ.span else {
            panic!("expected timed");
        };
        assert_eq!(start.hour(), 9, "wall clock must stay 09:00 across DST");
    }

    let occs_utc = EventOccurrence::expand(&[Arc::new(ev)], window, utc);
    let OccurrenceSpan::Timed {
        start: before_dst, ..
    } = occs_utc[0].span
    else {
        panic!("expected timed");
    };
    let OccurrenceSpan::Timed {
        start: after_dst, ..
    } = occs_utc[1].span
    else {
        panic!("expected timed");
    };
    assert_eq!(before_dst.hour(), 14);
    assert_eq!(after_dst.hour(), 13);
}

#[test]
fn bounds_hostile_secondly_rrule_without_hanging() {
    let utc: Tz = "UTC".parse().unwrap();
    let dt = |s| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap();
    let mut ev = CalendarEvent::new(
        EventUid::from_str("secondly@test").unwrap(),
        cal_id(),
        "Flood",
        EventTiming::zoned(utc, dt("2026-12-13 00:00:00"), dt("2026-12-13 00:01:00")),
    );
    ev.recurrence = Some(RecurrenceSpec {
        rule: Some(RecurrenceRule::from_str("FREQ=SECONDLY").unwrap()),
        rdates: Vec::new(),
        exdates: Vec::new(),
    });

    let window = DateWindow::single_day(NaiveDate::from_ymd_opt(2026, 12, 13).unwrap());
    let occs = EventOccurrence::expand(&[Arc::new(ev)], window, utc);
    assert!(occs.len() <= usize::from(MAX_INSTANCES_PER_EVENT));
}

#[test]
fn keeps_all_day_floating_utc_and_zoned_distinct_across_display_zones_and_dst() {
    // America/New_York springs forward on 2026-03-08 (EST -05:00 -> EDT -04:00).
    let ny: Tz = "America/New_York".parse().unwrap();
    let shanghai: Tz = "Asia/Shanghai".parse().unwrap();
    let utc: Tz = "UTC".parse().unwrap();
    let dt = |s| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap();
    let weekly_two = Some(RecurrenceSpec {
        rule: Some(RecurrenceRule::from_str("FREQ=WEEKLY;COUNT=2").unwrap()),
        rdates: Vec::new(),
        exdates: Vec::new(),
    });

    let mut all_day = CalendarEvent::new(
        EventUid::from_str("kind-allday@test").unwrap(),
        cal_id(),
        "AllDay",
        EventTiming::AllDay {
            start: NaiveDate::from_ymd_opt(2026, 3, 2).unwrap(),
            end_exclusive: NaiveDate::from_ymd_opt(2026, 3, 3).unwrap(),
        },
    );
    all_day.recurrence = weekly_two.clone();

    let mut floating = CalendarEvent::new(
        EventUid::from_str("kind-floating@test").unwrap(),
        cal_id(),
        "Floating",
        EventTiming::Floating {
            start: dt("2026-03-02 09:00:00"),
            end: dt("2026-03-02 10:00:00"),
        },
    );
    floating.recurrence = weekly_two.clone();

    let mut utc_ev = CalendarEvent::new(
        EventUid::from_str("kind-utc@test").unwrap(),
        cal_id(),
        "UTC",
        EventTiming::zoned(utc, dt("2026-03-02 14:00:00"), dt("2026-03-02 15:00:00")),
    );
    utc_ev.recurrence = weekly_two.clone();

    let mut zoned_ev = CalendarEvent::new(
        EventUid::from_str("kind-zoned@test").unwrap(),
        cal_id(),
        "ZonedNY",
        EventTiming::zoned(ny, dt("2026-03-02 09:00:00"), dt("2026-03-02 10:00:00")),
    );
    zoned_ev.recurrence = weekly_two;

    let events = vec![
        Arc::new(all_day),
        Arc::new(floating),
        Arc::new(utc_ev),
        Arc::new(zoned_ev),
    ];
    let window = DateWindow::new(
        NaiveDate::from_ymd_opt(2026, 3, 1).unwrap(),
        NaiveDate::from_ymd_opt(2026, 3, 15).unwrap(),
    );

    let in_ny = EventOccurrence::expand(&events, window, ny);
    let in_sh = EventOccurrence::expand(&events, window, shanghai);

    let hours_for = |occs: &[EventOccurrence], uid: &str| -> Vec<u32> {
        occs.iter()
            .filter(|o| o.event.uid.as_str() == uid)
            .map(|o| match o.span {
                OccurrenceSpan::Timed { start, .. } => start.hour(),
                OccurrenceSpan::AllDay { .. } => panic!("expected timed for {uid}"),
            })
            .collect()
    };

    // 1. AllDay remains OccurrenceSpan::AllDay on identical calendar dates in every display zone.
    for occs in [&in_ny, &in_sh] {
        let days: Vec<NaiveDate> = occs
            .iter()
            .filter(|o| o.event.uid.as_str() == "kind-allday@test")
            .map(|o| match o.span {
                OccurrenceSpan::AllDay { start, .. } => start,
                OccurrenceSpan::Timed { .. } => panic!("expected all-day"),
            })
            .collect();
        assert_eq!(
            days,
            vec![
                NaiveDate::from_ymd_opt(2026, 3, 2).unwrap(),
                NaiveDate::from_ymd_opt(2026, 3, 9).unwrap(),
            ]
        );
    }

    // 2. Floating keeps 09:00 local wall-clock in BOTH New York and Shanghai across DST.
    assert_eq!(hours_for(&in_ny, "kind-floating@test"), vec![9, 9]);
    assert_eq!(hours_for(&in_sh, "kind-floating@test"), vec![9, 9]);

    // 3. UTC (14:00Z) shifts from 09:00 EST -> 10:00 EDT in NY, and stays 22:00 CST in Shanghai.
    assert_eq!(hours_for(&in_ny, "kind-utc@test"), vec![9, 10]);
    assert_eq!(hours_for(&in_sh, "kind-utc@test"), vec![22, 22]);

    // 4. Zoned (09:00 NY) keeps 09:00 in NY across DST, shifting from 22:00 -> 21:00 in Shanghai.
    assert_eq!(hours_for(&in_ny, "kind-zoned@test"), vec![9, 9]);
    assert_eq!(hours_for(&in_sh, "kind-zoned@test"), vec![22, 21]);
}
