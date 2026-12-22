use super::super::model::{
    AlarmAnchor, AlarmTrigger, CalendarEvent, CalendarId, EventStatus, EventTiming, EventUid,
    ItipMethod, OccurrenceKey, PartStat, Participant, ParticipantRole, RecurrenceRule,
    RecurrenceSpec, Rgb,
};
use super::*;
use chrono::{Duration, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use std::str::FromStr;

fn cal_id() -> CalendarId {
    CalendarId::from_str("work").unwrap()
}

#[test]
fn unfolds_split_multibyte_utf8_at_byte_level_before_decoding() {
    // '日' is 3 UTF-8 bytes: 0xE6, 0x97, 0xA5. Split it across CRLF + SPACE!
    let mut raw = Vec::new();
    raw.extend_from_slice(
        b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:utf8-fold@test\r\n\
          DTSTART:20261213T100000Z\r\nDTEND:20261213T110000Z\r\nSUMMARY:",
    );
    raw.push(0xE6);
    raw.extend_from_slice(b"\r\n ");
    raw.extend_from_slice(&[0x97, 0xA5]);
    raw.extend_from_slice("历评审\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n".as_bytes());

    let doc = IcsDocument::parse(&raw, &cal_id()).unwrap();
    assert_eq!(doc.events.len(), 1);
    assert_eq!(doc.events[0].summary, "日历评审");
}

#[test]
fn parses_explicit_non_utf8_charset() {
    // ISO-8859-1 "Café" -> 0x43 0x61 0x66 0xE9
    let mut raw = Vec::new();
    raw.extend_from_slice(
        b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:latin1@test\r\n\
          DTSTART;VALUE=DATE:20261213\r\nSUMMARY:Caf",
    );
    raw.push(0xE9);
    raw.extend_from_slice(b"\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");

    let doc = IcsDocument::parse_with_charset(&raw, "iso-8859-1", &cal_id()).unwrap();
    assert_eq!(doc.events[0].summary, "Café");
}

#[test]
fn rejects_excessive_nesting_and_malformed_components() {
    let mut deep = String::new();
    for _ in 0..15 {
        deep.push_str("BEGIN:VCALENDAR\r\n");
    }
    for _ in 0..15 {
        deep.push_str("END:VCALENDAR\r\n");
    }
    assert!(matches!(
        IcsDocument::parse(deep.as_bytes(), &cal_id()),
        Err(IcsError::TooDeep { .. })
    ));

    let unclosed = b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:bad\r\nEND:VCALENDAR\r\n";
    assert!(matches!(
        IcsDocument::parse(unclosed, &cal_id()),
        Err(IcsError::Malformed(_))
    ));
}

#[test]
fn parses_duration_and_embedded_vtimezone_precedence() {
    let raw = concat!(
        "BEGIN:VCALENDAR\r\n",
        "VERSION:2.0\r\n",
        "BEGIN:VTIMEZONE\r\n",
        "TZID:Custom/Mars\r\n",
        "BEGIN:STANDARD\r\n",
        "DTSTART:19700101T000000\r\n",
        "TZOFFSETFROM:+0530\r\n",
        "TZOFFSETTO:+0530\r\n",
        "END:STANDARD\r\n",
        "END:VTIMEZONE\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:mars-sync@test\r\n",
        "DTSTART;TZID=Custom/Mars:20261213T100000\r\n",
        "DURATION:PT1H30M\r\n",
        "SUMMARY:Custom Zone Sync\r\n",
        "BEGIN:VALARM\r\n",
        "ACTION:DISPLAY\r\n",
        "TRIGGER:-PT15M\r\n",
        "END:VALARM\r\n",
        "BEGIN:VALARM\r\n",
        "ACTION:DISPLAY\r\n",
        "TRIGGER;RELATED=END:PT5M\r\n",
        "END:VALARM\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );
    let doc = IcsDocument::parse(raw.as_bytes(), &cal_id()).unwrap();
    assert_eq!(doc.events.len(), 1);
    let ev = &doc.events[0];
    let EventTiming::Zoned { start, end, tzid } = &ev.timing else {
        panic!("expected zoned timing");
    };
    assert_eq!(tzid, "Custom/Mars");
    assert_eq!(start.offset().local_minus_utc(), 5 * 3600 + 30 * 60);
    assert_eq!(*end - *start, Duration::minutes(90));
    assert_eq!(ev.alarms.len(), 2);
    assert_eq!(ev.alarms[0], AlarmTrigger::before_start(15));
    assert_eq!(
        ev.alarms[1],
        AlarmTrigger::Relative {
            offset: Duration::minutes(5),
            anchor: AlarmAnchor::End
        }
    );
}

#[test]
fn round_trip_serialization_folds_at_75_octets_on_utf8_boundaries() {
    let tz: Tz = "Asia/Shanghai".parse().unwrap();
    let start = NaiveDateTime::parse_from_str("2026-12-13 14:00:00", "%Y-%m-%d %H:%M:%S").unwrap();
    let end = NaiveDateTime::parse_from_str("2026-12-13 15:30:00", "%Y-%m-%d %H:%M:%S").unwrap();
    let mut ev = CalendarEvent::new(
        EventUid::from_str("roundtrip-utf8@gds.dev").unwrap(),
        cal_id(),
        "日历架构与Wayland协议深度评审：验证七十五字节UTF-8安全折行与逗号,分号;换行转义",
        EventTiming::zoned(tz, start, end),
    );
    ev.description = "Line 1, with comma; and semicolon\\backslash\nLine 2 in 中文".to_owned();
    ev.location = "Studio 4B, Hangzhou".to_owned();
    ev.conference_url = Some("https://meet.gds.dev/room-4b".to_owned());
    ev.categories = vec!["wayland".to_owned(), "design".to_owned()];
    ev.status = EventStatus::Tentative;
    ev.color = Some(Rgb::from_str("#14B8A6").unwrap());
    ev.recurrence = Some(RecurrenceSpec {
        rule: Some(RecurrenceRule::from_str("FREQ=WEEKLY;BYDAY=MO,WE").unwrap()),
        rdates: Vec::new(),
        exdates: vec![OccurrenceKey::Instant(
            Utc.with_ymd_and_hms(2026, 12, 16, 6, 0, 0).unwrap(),
        )],
    });
    ev.alarms = vec![AlarmTrigger::before_start(15)];
    ev.organizer = Some(Participant {
        address: "lin@gds.dev".to_owned(),
        common_name: Some("Lin, Chen".to_owned()),
        role: ParticipantRole::Chair,
        partstat: PartStat::Accepted,
        rsvp: false,
    });
    ev.attendees = vec![Participant {
        address: "atlas@gds.dev".to_owned(),
        common_name: Some("Atlas".to_owned()),
        role: ParticipantRole::Required,
        partstat: PartStat::NeedsAction,
        rsvp: true,
    }];
    ev.last_modified = Some(Utc.with_ymd_and_hms(2026, 12, 13, 1, 0, 0).unwrap());

    let doc = IcsDocument::new(Some(ItipMethod::Request), vec![ev.clone()]);
    let serialized = doc.to_ics();
    assert!(serialized.contains(&format!("PRODID:{PRODID}\r\n")));
    assert!(serialized.contains("VERSION:2.0\r\n"));
    assert!(serialized.contains("CALSCALE:GREGORIAN\r\n"));
    assert!(serialized.contains("BEGIN:VTIMEZONE\r\n"));
    for physical_line in serialized.split("\r\n") {
        assert!(
            physical_line.len() <= 75,
            "physical line exceeded 75 octets ({} bytes): {physical_line:?}",
            physical_line.len()
        );
    }

    let parsed = IcsDocument::parse(serialized.as_bytes(), &cal_id()).unwrap();
    assert!(parsed.warnings.is_empty());
    assert_eq!(parsed.method, Some(ItipMethod::Request));
    assert_eq!(parsed.events.len(), 1);
    let back = &parsed.events[0];
    assert_eq!(back.summary, ev.summary);
    assert_eq!(back.description, ev.description);
    assert_eq!(back.location, ev.location);
    assert_eq!(back.conference_url, ev.conference_url);
    assert_eq!(back.categories, ev.categories);
    assert_eq!(back.status, ev.status);
    assert_eq!(back.color, ev.color);
    assert_eq!(back.recurrence, ev.recurrence);
    assert_eq!(back.alarms, ev.alarms);
    assert_eq!(back.timing, ev.timing);
}

#[test]
fn generates_valid_itip_reply_for_invited_attendee() {
    let mut ev = CalendarEvent::new(
        EventUid::from_str("invite-1@example.org").unwrap(),
        cal_id(),
        "Protocol Sync",
        EventTiming::AllDay {
            start: NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(),
            end_exclusive: NaiveDate::from_ymd_opt(2026, 12, 16).unwrap(),
        },
    );
    ev.organizer = Some(Participant::new("org@example.org"));
    ev.attendees = vec![Participant {
        address: "atlas@gds.dev".to_owned(),
        common_name: Some("Atlas".to_owned()),
        role: ParticipantRole::Required,
        partstat: PartStat::NeedsAction,
        rsvp: true,
    }];
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 3, 0, 0).unwrap();

    assert!(matches!(
        ev.itip_reply("stranger@gds.dev", PartStat::Accepted, now),
        Err(ItipError::NotInvited(_))
    ));

    let reply_doc = ev
        .itip_reply("atlas@gds.dev", PartStat::Accepted, now)
        .unwrap();
    assert_eq!(reply_doc.method, Some(ItipMethod::Reply));
    let ics = reply_doc.to_ics();
    assert!(ics.contains("METHOD:REPLY\r\n"));
    assert!(ics.contains("PARTSTAT=ACCEPTED"));
    assert!(!ics.contains("RSVP=TRUE"));

    let reparsed = IcsDocument::parse(ics.as_bytes(), &cal_id()).unwrap();
    assert_eq!(reparsed.method, Some(ItipMethod::Reply));
    assert_eq!(reparsed.events[0].attendees.len(), 1);
    assert_eq!(reparsed.events[0].attendees[0].partstat, PartStat::Accepted);
}

#[test]
fn parses_vcalendar_1_0_vcs_with_quoted_printable_alarms_and_rrule() {
    use super::super::recurrence::{DateWindow, EventOccurrence};
    use std::sync::Arc;

    // "Café — 周会" UTF-8 QP with soft line wrap (`=\r\n`):
    // 'é' = C3 A9, '—' = E2 80 94, '周' = E5 91 A8, '会' = E4 BC 9A
    let raw = concat!(
        "BEGIN:VCALENDAR\r\n",
        "VERSION:1.0\r\n",
        "BEGIN:VEVENT\r\n",
        "DCREATED:20261201T080000Z\r\n",
        "DTSTART:20261214T090000Z\r\n",
        "DTEND:20261214T100000Z\r\n",
        "SUMMARY;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:Caf=C3=A9 =E2=80=94 =\r\n",
        "=E5=91=A8=E4=BC=9A\r\n",
        "CATEGORIES:WORK;OPS\r\n",
        "STATUS:NEEDS ACTION\r\n",
        "RRULE:W1 MO WE FR #6\r\n",
        "DALARM:20261214T084500Z;;;Heads up\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );

    let doc = IcsDocument::parse(raw.as_bytes(), &cal_id()).unwrap();
    assert!(
        doc.warnings
            .iter()
            .any(|w| w == "normalized vCalendar 1.0 (.vcs) to RFC 5545")
    );
    assert_eq!(doc.events.len(), 1);
    let ev = &doc.events[0];
    assert_eq!(ev.summary, "Café — 周会");
    assert!(ev.uid.as_str().starts_with("vcs-"));
    assert!(ev.uid.as_str().ends_with("@gds-calendar.local"));
    assert_eq!(ev.categories, vec!["WORK", "OPS"]);
    assert_eq!(ev.status, EventStatus::Tentative);
    assert_eq!(ev.alarms, vec![AlarmTrigger::before_start(15)]);
    assert_eq!(
        ev.recurrence
            .as_ref()
            .and_then(|r| r.rule.as_ref())
            .map(RecurrenceRule::as_str),
        Some("FREQ=WEEKLY;INTERVAL=1;BYDAY=MO,WE,FR;COUNT=6")
    );

    let occs = EventOccurrence::expand(
        &[Arc::new(ev.clone())],
        DateWindow::new(
            NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
            NaiveDate::from_ymd_opt(2027, 1, 1).unwrap(),
        ),
        chrono_tz::UTC,
    );
    assert_eq!(occs.len(), 6);

    // Verify deterministic UID synthesis across repeated parses.
    let doc2 = IcsDocument::parse(raw.as_bytes(), &cal_id()).unwrap();
    assert_eq!(doc2.events[0].uid, ev.uid);

    // Verify remaining vCalendar 1.0 RRULE translations.
    let cases = [
        ("D2 #5", "FREQ=DAILY;INTERVAL=2;COUNT=5"),
        ("MP1 2+ TU #4", "FREQ=MONTHLY;INTERVAL=1;BYDAY=2TU;COUNT=4"),
        (
            "MD1 15 #12",
            "FREQ=MONTHLY;INTERVAL=1;BYMONTHDAY=15;COUNT=12",
        ),
        ("YM1 6 #0", "FREQ=YEARLY;INTERVAL=1;BYMONTH=6"),
    ];
    for (v1_rule, expected) in cases {
        let sample = format!(
            "BEGIN:VCALENDAR\r\nVERSION:1.0\r\nBEGIN:VEVENT\r\n\
             DTSTART:20261214T090000Z\r\nDTEND:20261214T100000Z\r\n\
             RRULE:{v1_rule}\r\nSUMMARY:Test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let parsed = IcsDocument::parse(sample.as_bytes(), &cal_id()).unwrap();
        assert_eq!(parsed.events.len(), 1, "failed for {v1_rule}");
        assert_eq!(
            parsed.events[0]
                .recurrence
                .as_ref()
                .and_then(|r| r.rule.as_ref())
                .map(RecurrenceRule::as_str),
            Some(expected),
            "mismatch for {v1_rule}"
        );
    }
}
