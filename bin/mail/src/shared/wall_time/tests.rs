use super::*;
#[test]
fn spring_gap_and_two_fall_instants_are_distinct() {
    let tz = chrono_tz::America::New_York;
    assert!(candidates(date("2026-03-08 02:15").unwrap(), &tz, tz.name()).is_empty());
    let times = candidates(date("2026-11-01 01:30").unwrap(), &tz, tz.name());
    assert_eq!(times.len(), 2);
    assert_eq!(times[1].due - times[0].due, 3600);
    assert!(times[0].wall.ends_with("-04:00"));
    assert!(times[1].wall.ends_with("-05:00"));
}
