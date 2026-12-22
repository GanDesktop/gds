use chrono::NaiveTime;

use super::time_field::{HourCycle, SegmentEditor, TimePrecision, TimeSegment};

#[test]
fn segment_editor_24h_typing_and_stepping() {
    let mut ed = SegmentEditor::new(
        NaiveTime::from_hms_opt(9, 30, 0).expect("valid time"),
        TimePrecision::Minute,
        HourCycle::H23,
    );
    assert_eq!(ed.display(TimeSegment::Hour), "09");
    assert_eq!(ed.display(TimeSegment::Minute), "30");

    // Typing '2' then '3' sets hour to 23 and advances to Minute.
    ed.push_digit(2);
    assert_eq!(ed.display(TimeSegment::Hour), "02");
    assert_eq!(ed.active, TimeSegment::Hour);
    ed.push_digit(3);
    assert_eq!(ed.display(TimeSegment::Hour), "23");
    assert_eq!(ed.active, TimeSegment::Minute);

    // Stepping minute past 59 wraps cleanly to 00.
    ed.push_digit(5);
    ed.push_digit(9);
    ed.select(TimeSegment::Minute);
    ed.step(1);
    assert_eq!(ed.display(TimeSegment::Minute), "00");
}

#[test]
fn segment_editor_12h_period_and_seconds() {
    let mut ed = SegmentEditor::new(
        NaiveTime::from_hms_opt(14, 5, 45).expect("valid time"),
        TimePrecision::Second,
        HourCycle::H12,
    );
    assert_eq!(ed.display(TimeSegment::Hour), "02");
    assert_eq!(ed.display(TimeSegment::Minute), "05");
    assert_eq!(ed.display(TimeSegment::Second), "45");
    assert_eq!(ed.display(TimeSegment::Period), "PM");

    ed.set_period(false);
    assert_eq!(
        ed.time,
        NaiveTime::from_hms_opt(2, 5, 45).expect("valid time")
    );
    assert_eq!(ed.display(TimeSegment::Period), "AM");
}
