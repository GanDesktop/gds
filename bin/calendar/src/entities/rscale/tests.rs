use super::super::ics::IcsDocument;
use super::super::model::{
    CalendarEvent, CalendarId, EventTiming, OccurrenceKey, RecurrenceRule, RecurrenceSpec,
    RuleError,
};
use super::super::recurrence::DateWindow;
use super::*;
use chrono::NaiveDate;
use std::str::FromStr;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).expect("valid date")
}

fn cal_id() -> CalendarId {
    CalendarId::from_str("work").expect("valid cal id")
}

fn make_all_day_event(start: NaiveDate, rrule: &str) -> CalendarEvent {
    let mut ev = CalendarEvent::new(
        "rscale-test@gds.dev".parse().expect("uid"),
        cal_id(),
        "Lunar Series",
        EventTiming::AllDay {
            start,
            end_exclusive: start.succ_opt().expect("next day"),
        },
    );
    ev.recurrence = Some(RecurrenceSpec {
        rule: Some(RecurrenceRule::from_str(rrule).expect("valid rrule")),
        rdates: Vec::new(),
        exdates: Vec::new(),
    });
    ev
}

#[test]
fn skip_without_rscale_is_rejected() {
    let err = RecurrenceRule::from_str("FREQ=YEARLY;SKIP=OMIT").unwrap_err();
    assert!(
        matches!(err, RuleError::Invalid(_)),
        "unexpected error: {err:?}"
    );
    let err2 = RecurrenceRule::from_str("FREQ=MONTHLY;BYMONTHDAY=31;SKIP=BACKWARD").unwrap_err();
    assert!(
        matches!(err2, RuleError::Invalid(_)),
        "unexpected error: {err2:?}"
    );
}

#[test]
fn chinese_new_year_expands_accurately_2025_to_2027() {
    let ev = make_all_day_event(
        d(2025, 1, 29),
        "RSCALE=CHINESE;FREQ=YEARLY;BYMONTH=1;BYMONTHDAY=1",
    );
    let rule = RscaleRule::parse(
        ev.recurrence
            .as_ref()
            .expect("rec")
            .rule
            .as_ref()
            .expect("rule")
            .as_str(),
    )
    .expect("parsed rscale");
    let window = DateWindow::new(d(2025, 1, 1), d(2028, 1, 1));
    let keys = expand_rscale_keys(&ev, &rule, window);
    let dates: Vec<NaiveDate> = keys
        .into_iter()
        .map(|k| match k {
            OccurrenceKey::Date(day) => day,
            other => panic!("expected Date key, got {other:?}"),
        })
        .collect();
    assert_eq!(dates, vec![d(2025, 1, 29), d(2026, 2, 17), d(2027, 2, 6)]);
}

#[test]
fn leap_month_skip_policies_across_2025_and_2026() {
    // 2025 has leap 6th month starting 2025-07-25; 2026 has no leap 6th month.
    let window = DateWindow::new(d(2025, 1, 1), d(2027, 1, 1));

    let expand_dates = |skip: &str| {
        let rrule = format!("RSCALE=CHINESE;FREQ=YEARLY;BYMONTH=6L;BYMONTHDAY=1;SKIP={skip}");
        let ev = make_all_day_event(d(2025, 7, 25), &rrule);
        let parsed = RscaleRule::parse(&rrule).expect("parse");
        expand_rscale_keys(&ev, &parsed, window)
            .into_iter()
            .map(|k| k.date_in(chrono_tz::UTC))
            .collect::<Vec<_>>()
    };

    assert_eq!(expand_dates("OMIT"), vec![d(2025, 7, 25)]);
    // 2026 regular 6th lunar month starts 2026-07-14; 7th starts 2026-08-13.
    assert_eq!(
        expand_dates("BACKWARD"),
        vec![d(2025, 7, 25), d(2026, 7, 14)]
    );
    assert_eq!(
        expand_dates("FORWARD"),
        vec![d(2025, 7, 25), d(2026, 8, 13)]
    );
}

#[test]
fn missing_day_30_in_29_day_lunar_month_respects_skip() {
    // Chinese 2025 month 12 (腊月小): starts 2026-01-19, has 29 days (last day 2026-02-16, next day 2026-02-17 春节).
    let window = DateWindow::new(d(2026, 1, 1), d(2026, 4, 1));
    let expand_dates = |skip: &str| {
        let rrule = format!("RSCALE=CHINESE;FREQ=YEARLY;BYMONTH=12;BYMONTHDAY=30;SKIP={skip}");
        let ev = make_all_day_event(d(2025, 1, 28), &rrule);
        let parsed = RscaleRule::parse(&rrule).expect("parse");
        expand_rscale_keys(&ev, &parsed, window)
            .into_iter()
            .map(|k| k.date_in(chrono_tz::UTC))
            .collect::<Vec<_>>()
    };

    assert!(expand_dates("OMIT").is_empty());
    assert_eq!(expand_dates("BACKWARD"), vec![d(2026, 2, 16)]);
    assert_eq!(expand_dates("FORWARD"), vec![d(2026, 2, 17)]);
}

#[test]
fn ics_round_trip_preserves_rscale_and_skip() {
    let rrule = "RSCALE=CHINESE;FREQ=YEARLY;BYMONTH=5L;BYMONTHDAY=5;SKIP=BACKWARD";
    let ev = make_all_day_event(d(2025, 7, 25), rrule);
    let doc = IcsDocument::new(None, vec![ev]);
    let ics = doc.to_ics();
    assert!(ics.contains("RSCALE=CHINESE"), "ics missing RSCALE:\n{ics}");
    assert!(ics.contains("SKIP=BACKWARD"), "ics missing SKIP:\n{ics}");

    let parsed = IcsDocument::parse(ics.as_bytes(), &cal_id()).expect("parse");
    assert!(
        parsed.warnings.is_empty(),
        "warnings: {:?}",
        parsed.warnings
    );
    let rule = parsed.events[0]
        .recurrence
        .as_ref()
        .expect("rec")
        .rule
        .as_ref()
        .expect("rule");
    assert_eq!(rule.as_str(), rrule);
    assert!(rule.is_non_gregorian());
    assert_eq!(rule.rscale(), Some("CHINESE"));
    assert!(rule.describe().contains("Chinese lunar"));
}

#[test]
fn cloud_fallback_pre_expands_five_years_of_rdates_without_rrule() {
    let ev = make_all_day_event(
        d(2025, 1, 29),
        "RSCALE=CHINESE;FREQ=YEARLY;BYMONTH=1;BYMONTHDAY=1",
    );
    let fallback = expand_rscale_for_cloud_fallback(&ev, DEFAULT_CLOUD_FALLBACK_YEARS);
    let spec = fallback.recurrence.as_ref().expect("recurrence kept");
    assert!(spec.rule.is_none(), "RSCALE rule must be stripped");
    assert_eq!(spec.rdates.len(), 4, "DTSTART + 4 RDATEs = 5 years");
    assert_eq!(spec.rdates[0], OccurrenceKey::Date(d(2026, 2, 17)));
    assert_eq!(spec.rdates[1], OccurrenceKey::Date(d(2027, 2, 6)));
}
