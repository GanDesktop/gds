use super::*;
use crate::entities::message::Message;
use crate::features::calendar::{Dates, dates_in};
use base64::{Engine as _, engine::general_purpose::STANDARD};

const CUSTOM: &str = "BEGIN:VTIMEZONE\nTZID:Private/Eastern\nBEGIN:DAYLIGHT\nDTSTART:20070311T020000\nTZOFFSETFROM:-0500\nTZOFFSETTO:-0400\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU\nEND:DAYLIGHT\nBEGIN:STANDARD\nDTSTART:20071104T020000\nTZOFFSETFROM:-0400\nTZOFFSETTO:-0500\nRRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU\nEND:STANDARD\nEND:VTIMEZONE\n";
fn document(zone: &str, events: &[&str]) -> String {
    let mut data = format!("BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//Example//Calendar//EN\n{zone}");
    for (i, e) in events.iter().enumerate() {
        data.push_str(&format!(
            "BEGIN:VEVENT\nUID:event-{i}\nDTSTAMP:20250101T000000Z\n{e}\nEND:VEVENT\n"
        ));
    }
    data.push_str("END:VCALENDAR\n");
    data.replace('\n', "\r\n")
}
fn clock(when: &When) -> String {
    match when {
        When::Zoned { time, .. } => time.to_rfc3339(),
        _ => panic!("expected a zoned time"),
    }
}
#[test]
fn folds_gaps_and_duration_use_the_correct_dst_transition() {
    for (z, id) in [("", "America/New_York"), (CUSTOM, "Private/Eastern")] {
        let before = format!("DTSTART;TZID={id}:20250308T090000\nDURATION:P1D");
        let gap = format!("DTSTART;TZID={id}:20250309T023000");
        let fold = format!("DTSTART;TZID={id}:20251102T013000");
        let after = format!("DTSTART;TZID={id}:20251102T023000");
        let absolute = format!("DTSTART;TZID={id}:20250308T090000\nDURATION:PT24H");
        let calendar = document(z, &[&before, &gap, &fold, &after, &absolute]);
        let events = parse(calendar.as_bytes(), None).expect("valid calendar");
        let times = events
            .iter()
            .map(|e| e.times.as_ref().expect("event times"))
            .collect::<Vec<_>>();
        assert_eq!(clock(&times[0].start), "2025-03-08T09:00:00-05:00");
        assert_eq!(
            clock(times[0].end.as_ref().expect("end")),
            "2025-03-09T09:00:00-04:00"
        );
        assert_eq!(clock(&times[1].start), "2025-03-09T02:30:00-05:00");
        assert_eq!(clock(&times[2].start), "2025-11-02T01:30:00-04:00");
        assert_eq!(clock(&times[3].start), "2025-11-02T02:30:00-05:00");
        assert_eq!(
            clock(times[4].end.as_ref().expect("end")),
            "2025-03-09T10:00:00-04:00"
        );
        let Dates::Zoned { local, .. } = dates_in(times[0], &chrono_tz::Europe::Berlin) else {
            panic!("expected timezone")
        };
        assert_eq!(local, "2025-03-08 15:00 +01:00 → 2025-03-09 14:00 +01:00");
    }
}
#[test]
fn dates_floating_utc_and_bad_siblings_are_distinct() {
    let raw = document(
        "",
        &[
            "SUMMARY:March\\, planning\nDTSTART;VALUE=DATE:20260228\nDTEND;VALUE=DATE:20260302",
            "DTSTART:20260309T023000",
            "DTSTART:20260309T023000Z",
            "DTSTART;TZID=Undeclared/Zone:20260309T023000",
            "DTSTART:20261311T120000Z",
            "DTSTART:20260309T120000Z\nDURATION:PT1H\nDTEND:20260309T130000Z",
        ],
    );
    let events = parse(raw.as_bytes(), None).expect("calendar");
    assert_eq!(events[0].summary, "March, planning");
    let Dates::AllDay(range) = dates_in(
        events[0].times.as_ref().expect("date"),
        &chrono_tz::Asia::Shanghai,
    ) else {
        panic!("all day")
    };
    assert_eq!(range, "2026-02-28 → 2026-03-01");
    assert!(matches!(
        &events[1].times,
        Ok(Period {
            start: When::Floating(_),
            end: None
        })
    ));
    assert_eq!(
        clock(&events[2].times.as_ref().expect("UTC").start),
        "2026-03-09T02:30:00+00:00"
    );
    assert!(matches!(&events[3].times,Err(Issue::UnknownZone(s)) if s=="Undeclared/Zone"));
    assert!(matches!(&events[4].times, Err(Issue::Invalid)));
    assert!(matches!(&events[5].times, Err(Issue::Invalid)));
}
#[test]
fn embedded_declared_zone_overrides_tzdb_and_rdates_apply() {
    let vtz = "BEGIN:VTIMEZONE\nTZID:Europe/Berlin\nBEGIN:STANDARD\nDTSTART:20100101T000000\nTZOFFSETFROM:+0320\nTZOFFSETTO:+0320\nEND:STANDARD\nBEGIN:DAYLIGHT\nDTSTART:20220401T000000\nTZOFFSETFROM:+0320\nTZOFFSETTO:+0420\nRDATE:20260401T000000\nEND:DAYLIGHT\nBEGIN:STANDARD\nDTSTART:20220901T000000\nTZOFFSETFROM:+0420\nTZOFFSETTO:+0320\nEND:STANDARD\nEND:VTIMEZONE\n";
    let raw = document(
        vtz,
        &[
            "DTSTART;TZID=Europe/Berlin:20260301T120000",
            "DTSTART;TZID=Europe/Berlin:20260501T120000",
        ],
    );
    let events = parse(raw.as_bytes(), None).expect("custom zone");
    assert_eq!(
        clock(&events[0].times.as_ref().expect("winter").start),
        "2026-03-01T12:00:00+03:20"
    );
    assert_eq!(
        clock(&events[1].times.as_ref().expect("summer").start),
        "2026-05-01T12:00:00+04:20"
    );
}
#[test]
fn mime_parts_share_original_bytes_and_survive_bad_calendar_or_transfer() {
    let doc = document(
        "",
        &[
            "DTSTART:20260407T180000Z\nSUMMARY:审阅\nLOCATION:Main\\, Hall\nORGANIZER;CN=\"Project lead\":mailto:lead@example.test",
        ],
    );
    // Fold within a multi-byte UTF-8 scalar, as permitted by the RFC's unfolding guidance.
    let mut folded = doc.into_bytes();
    let at = folded
        .windows(3)
        .position(|w| w == "审".as_bytes())
        .expect("summary")
        + 1;
    folded.splice(at..at, b"\r\n ".iter().copied());
    let other = b"not a calendar\r\n";
    let mime = format!(
        "Subject: Calendar fixture\r\nContent-Type: multipart/mixed; boundary=m42\r\n\r\n--m42\r\nContent-Type: multipart/alternative; boundary=a42\r\n\r\n--a42\r\nContent-Type: text/plain\r\n\r\nBody\r\n--a42\r\nContent-Type: text/calendar; charset=UTF-8; method=REQUEST\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--a42--\r\n--m42\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=other.ICS\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--m42\r\nContent-Type: text/calendar\r\nContent-Transfer-Encoding: base64\r\n\r\n%%%\r\n--m42--\r\n",
        STANDARD.encode(&folded),
        STANDARD.encode(other)
    );
    let msg = Message::parse(mime.as_bytes()).expect("message");
    assert!(msg.text.contains("Body"));
    assert_eq!(msg.attachments.len(), 3);
    let parts: Vec<_> = msg
        .attachments
        .iter()
        .map(|a| a.invitation.as_ref().expect("invitation"))
        .collect();
    assert!(Arc::ptr_eq(
        &parts[0].bytes,
        msg.attachments[0].bytes.as_ref().expect("decoded")
    ));
    assert_eq!(&*parts[0].bytes, folded.as_slice());
    let ev = &parts[0].events().as_ref().expect("parsed")[0];
    assert_eq!(
        (&ev.summary, &ev.location, &ev.organizer),
        (
            &"审阅".into(),
            &"Main, Hall".into(),
            &"Project lead <lead@example.test>".into()
        )
    );
    assert_eq!(&*parts[1].bytes, other);
    assert!(matches!(parts[1].events(), Err(Issue::Invalid)));
    assert_eq!(&*parts[2].bytes, b"%%%");
    assert!(matches!(parts[2].events(), Err(Issue::Transfer)));
    let inline = format!(
        "Content-Type: text/plain; name=invitation.iCs\r\n\r\n{}",
        String::from_utf8_lossy(other)
    );
    assert!(
        Message::parse(inline.as_bytes())
            .expect("plain ics")
            .attachments[0]
            .invitation
            .is_some()
    );
}

#[test]
fn recurrence_cutoff_limits_and_unavailable_originals() {
    // 06:00 UTC is 01:00 before this US transition; the 02:00 onset falls beyond UNTIL.
    let zone = CUSTOM.replace(
        "BYMONTH=3;BYDAY=2SU",
        "BYMONTH=3;BYDAY=2SU;UNTIL=20250309T060000Z",
    );
    let data = document(&zone, &["DTSTART;TZID=Private/Eastern:20250401T120000"]);
    let events = parse(data.as_bytes(), None).expect("limited zone");
    assert_eq!(
        clock(&events[0].times.as_ref().expect("period").start),
        "2025-04-01T12:00:00-05:00"
    );
    let large = vec![b'x'; 1024 * 1024 + 1];
    let calendar = Invitation::new(Arc::from(large.clone()), false, None);
    assert!(matches!(calendar.events(), Err(Issue::Limit)));
    assert_eq!(calendar.bytes.len(), large.len());
    let invalid = Invitation::new(Arc::from(&b"\xff"[..]), false, None);
    assert!(matches!(invalid.events(), Err(Issue::Invalid)));
    assert_eq!(&*invalid.bytes, b"\xff");
}
