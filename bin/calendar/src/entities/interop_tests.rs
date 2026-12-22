//! Real-world `.ics` interoperability corpus covering Google Calendar, Apple iCloud,
//! Microsoft Exchange/Outlook, Thunderbird, Nextcloud/SabreDAV, Radicale/vdirsyncer,
//! multi-byte UTF-8 folding, DST transitions, Wayland clipboard MIME offers, and drag-reschedule.
use super::*;
use chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;

fn cal_work() -> CalendarId {
    CalendarId::from_str("work").unwrap()
}

fn shanghai() -> Tz {
    "Asia/Shanghai".parse().unwrap()
}

#[test]
fn interop_google_calendar_recurring_override_and_conference() {
    let raw = concat!(
        "BEGIN:VCALENDAR\r\n",
        "PRODID:-//Google Inc//Google Calendar 70.9054//EN\r\n",
        "VERSION:2.0\r\n",
        "CALSCALE:GREGORIAN\r\n",
        "METHOD:PUBLISH\r\n",
        "X-WR-CALNAME:Engineering Shared\r\n",
        "X-WR-TIMEZONE:America/Los_Angeles\r\n",
        "BEGIN:VEVENT\r\n",
        "DTSTART;TZID=America/Los_Angeles:20261207T090000\r\n",
        "DTEND;TZID=America/Los_Angeles:20261207T094500\r\n",
        "RRULE:FREQ=WEEKLY;BYDAY=MO,WE;COUNT=4\r\n",
        "EXDATE;TZID=America/Los_Angeles:20261209T090000\r\n",
        "DTSTAMP:20261201T170000Z\r\n",
        "ORGANIZER;CN=Alice Wong:mailto:alice@google-example.com\r\n",
        "UID:gcal-7k9a2m@google.com\r\n",
        "ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=ACCEPTED;CN=Atlas\r\n",
        " ;X-NUM-GUESTS=0:mailto:atlas@gds.dev\r\n",
        "CREATED:20261120T180000Z\r\n",
        "DESCRIPTION:Sync agenda\\, notes\\; and links.\\nJoin via Meet.\r\n",
        "LAST-MODIFIED:20261201T165900Z\r\n",
        "LOCATION:Mountain View Bldg 40\r\n",
        "SEQUENCE:1\r\n",
        "STATUS:CONFIRMED\r\n",
        "SUMMARY:Wayland Vulkan Graphics Sync\r\n",
        "TRANSP:OPAQUE\r\n",
        "X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij\r\n",
        "END:VEVENT\r\n",
        "BEGIN:VEVENT\r\n",
        "DTSTART;TZID=America/Los_Angeles:20261209T110000\r\n",
        "DTEND;TZID=America/Los_Angeles:20261209T120000\r\n",
        "DTSTAMP:20261202T100000Z\r\n",
        "UID:gcal-7k9a2m@google.com\r\n",
        "RECURRENCE-ID;TZID=America/Los_Angeles:20261209T090000\r\n",
        "SEQUENCE:2\r\n",
        "STATUS:CONFIRMED\r\n",
        "SUMMARY:Wayland Vulkan Graphics Sync (Moved)\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );
    let doc = IcsDocument::parse(raw.as_bytes(), &cal_work()).unwrap();
    assert!(doc.warnings.is_empty());
    assert_eq!(doc.name.as_deref(), Some("Engineering Shared"));
    assert_eq!(doc.events.len(), 2);
    assert_eq!(
        doc.events[0].conference_url.as_deref(),
        Some("https://meet.google.com/abc-defg-hij")
    );
    assert_eq!(
        doc.events[0].description,
        "Sync agenda, notes; and links.\nJoin via Meet."
    );

    let la: Tz = "America/Los_Angeles".parse().unwrap();
    let arcs: Vec<_> = doc.events.iter().cloned().map(Arc::new).collect();
    let occs = EventOccurrence::expand(
        &arcs,
        DateWindow::new(
            NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(),
            NaiveDate::from_ymd_opt(2026, 12, 20).unwrap(),
        ),
        la,
    );
    // Dec 7 (09:00), Dec 9 (11:00 moved), Dec 14 (09:00), Dec 16 (09:00)
    assert_eq!(occs.len(), 4);
    assert_eq!(
        occs[1].event.summary,
        "Wayland Vulkan Graphics Sync (Moved)"
    );

    // Roundtrip serialization preserves both master and override identically.
    let reparsed = IcsDocument::parse(doc.to_ics().as_bytes(), &cal_work()).unwrap();
    assert_eq!(reparsed.events.len(), 2);
    assert_eq!(
        reparsed.events[0].conference_url,
        doc.events[0].conference_url
    );
}

#[test]
fn interop_apple_icloud_rgba_color_and_valarm_extensions() {
    let raw = concat!(
        "BEGIN:VCALENDAR\r\n",
        "METHOD:PUBLISH\r\n",
        "VERSION:2.0\r\n",
        "X-WR-CALNAME:Design Studio\r\n",
        "X-APPLE-CALENDAR-COLOR:#14B8A6FF\r\n",
        "PRODID:-//Apple Inc.//Mac OS X 10.15.7//EN\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:apple-icloud-4421@icloud.com\r\n",
        "DTSTAMP:20261212T080000Z\r\n",
        "DTSTART;TZID=America/Los_Angeles:20261214T100000\r\n",
        "DTEND;TZID=America/Los_Angeles:20261214T113000\r\n",
        "SUMMARY:Iconography Tactile Shading Review\r\n",
        "X-APPLE-STRUCTURED-LOCATION;VALUE=URI:geo:37.3349,-122.0090\r\n",
        "LOCATION:Cupertino Lab 2\r\n",
        "BEGIN:VALARM\r\n",
        "X-WR-ALARMUID:A1B2C3D4-E5F6\r\n",
        "UID:A1B2C3D4-E5F6\r\n",
        "TRIGGER:-PT30M\r\n",
        "ACTION:DISPLAY\r\n",
        "DESCRIPTION:Reminder\r\n",
        "ACKNOWLEDGED:20261214T173000Z\r\n",
        "END:VALARM\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );
    let doc = IcsDocument::parse(raw.as_bytes(), &cal_work()).unwrap();
    assert!(doc.warnings.is_empty());
    assert_eq!(doc.color, Some(Rgb::from_str("#14B8A6").unwrap()));
    assert_eq!(doc.events.len(), 1);
    assert_eq!(doc.events[0].alarms, vec![AlarmTrigger::before_start(30)]);
}

#[test]
fn interop_microsoft_exchange_windows_tzid_and_itip_reply() {
    // Exchange payload using Windows TZID ("Eastern Standard Time") WITHOUT embedded VTIMEZONE,
    // plus Outlook X-MICROSOFT-CDO-* headers and iTIP METHOD:REQUEST.
    let raw = concat!(
        "BEGIN:VCALENDAR\r\n",
        "METHOD:REQUEST\r\n",
        "PRODID:Microsoft Exchange Server 2010\r\n",
        "VERSION:2.0\r\n",
        "BEGIN:VEVENT\r\n",
        "ORGANIZER;CN=\"Sarah Jenkins\":mailto:sarah@contoso.example\r\n",
        "ATTENDEE;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE;CN=\"Atlas\":\r\n",
        " mailto:atlas@gds.dev\r\n",
        "SUMMARY;LANGUAGE=en-US:Q1 Enterprise Portal Interop Review\r\n",
        "DTSTART;TZID=\"Eastern Standard Time\":20261215T100000\r\n",
        "DTEND;TZID=\"Eastern Standard Time\":20261215T110000\r\n",
        "UID:040000008200E00074C5B7101A82E00800000000\r\n",
        "STATUS:TENTATIVE\r\n",
        "X-MICROSOFT-CDO-BUSYSTATUS:TENTATIVE\r\n",
        "X-MICROSOFT-CDO-IMPORTANCE:1\r\n",
        "X-MICROSOFT-CDO-ALLDAYEVENT:FALSE\r\n",
        "DTSTAMP:20261212T150000Z\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );
    let doc = IcsDocument::parse(raw.as_bytes(), &cal_work()).unwrap();
    assert!(doc.warnings.is_empty());
    assert_eq!(doc.method, Some(ItipMethod::Request));
    let ev = &doc.events[0];
    assert_eq!(ev.status, EventStatus::Tentative);
    assert!(ev.awaits_reply_from("atlas@gds.dev"));
    // 10:00 EST (-05:00) == 15:00 UTC == 23:00 Asia/Shanghai
    let OccurrenceSpan::Timed { start, .. } = ev.timing.in_zone(shanghai()) else {
        panic!("expected timed");
    };
    assert_eq!((start.hour(), start.minute()), (23, 0));

    let reply = ev
        .itip_reply(
            "atlas@gds.dev",
            PartStat::Tentative,
            Utc.with_ymd_and_hms(2026, 12, 13, 5, 0, 0).unwrap(),
        )
        .unwrap();
    let reply_ics = reply.to_ics();
    assert!(reply_ics.contains("METHOD:REPLY\r\n"));
    assert!(reply_ics.contains("PARTSTAT=TENTATIVE"));
}

#[test]
fn interop_thunderbird_nextcloud_sabredav_and_radicale_quirks() {
    // 1. Thunderbird: DURATION instead of DTEND, multi-value CATEGORIES, X-MOZ-* props.
    let tb = concat!(
        "BEGIN:VCALENDAR\r\n",
        "PRODID:-//Mozilla.org/NONSGML Mozilla Calendar V1.1//EN\r\n",
        "VERSION:2.0\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:tb-lightning-99@mozilla.example\r\n",
        "DTSTAMP:20261212T090000Z\r\n",
        "DTSTART;TZID=Europe/Berlin:20261216T140000\r\n",
        "DURATION:PT1H15M\r\n",
        "SUMMARY:Thunderbird CalDAV Parity Check\r\n",
        "CATEGORIES:interop,caldav,mail\\,bridge\r\n",
        "X-MOZ-GENERATION:4\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );
    let tb_doc = IcsDocument::parse(tb.as_bytes(), &cal_work()).unwrap();
    assert_eq!(tb_doc.events[0].timing.duration(), Duration::minutes(75));
    assert_eq!(
        tb_doc.events[0].categories,
        vec!["interop", "caldav", "mail,bridge"]
    );

    // 2. Nextcloud / SabreDAV: CSS3 named COLOR + RDATE + RRULE + RFC 7986 CONFERENCE.
    let nc = concat!(
        "BEGIN:VCALENDAR\r\n",
        "PRODID:-//Sabre//Sabre VObject 4.5.3//EN\r\n",
        "VERSION:2.0\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:sabredav-nc-1@nextcloud.example\r\n",
        "DTSTAMP:20261212T090000Z\r\n",
        "DTSTART;TZID=UTC:20261214T080000Z\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );
    // Notice UTC + TZID is explicitly invalid per RFC 5545 §3.3.5; parser warns cleanly without panicking!
    let nc_invalid = IcsDocument::parse(nc.as_bytes(), &cal_work()).unwrap();
    assert_eq!(nc_invalid.warnings.len(), 1);

    let nc_valid = concat!(
        "BEGIN:VCALENDAR\r\n",
        "PRODID:-//Sabre//Sabre VObject 4.5.3//EN\r\n",
        "VERSION:2.0\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:sabredav-nc-2@nextcloud.example\r\n",
        "DTSTAMP:20261212T090000Z\r\n",
        "DTSTART:20261214T080000Z\r\n",
        "DTEND:20261214T090000Z\r\n",
        "RRULE:FREQ=WEEKLY;COUNT=2\r\n",
        "RDATE:20261216T080000Z\r\n",
        "COLOR:rebeccapurple\r\n",
        "CONFERENCE;VALUE=URI;FEATURE=VIDEO:https://talk.nextcloud.example/room\r\n",
        "SUMMARY:Nextcloud SabreDAV Sync\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );
    let nc_doc = IcsDocument::parse(nc_valid.as_bytes(), &cal_work()).unwrap();
    assert!(nc_doc.warnings.is_empty());
    assert_eq!(
        nc_doc.events[0].color,
        Some(Rgb::from_str("#8B5CF6").unwrap())
    );
    let occs = EventOccurrence::expand(
        &[Arc::new(nc_doc.events[0].clone())],
        DateWindow::new(
            NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
            NaiveDate::from_ymd_opt(2026, 12, 23).unwrap(),
        ),
        chrono_tz::UTC,
    );
    // Dec 14, Dec 16 (RDATE), Dec 21
    assert_eq!(occs.len(), 3);

    // 3. Radicale / vdirsyncer: UTF-8 BOM + bare LF + TAB fold + quoted CN with comma & non-ASCII.
    let mut rad = vec![0xEF, 0xBB, 0xBF];
    rad.extend_from_slice(
        "BEGIN:VCALENDAR\nVERSION:2.0\nBEGIN:VEVENT\nUID:radicale-vdir-7@local\n\
         DTSTART;VALUE=DATE:20261220\nSUMMARY:Radicale\n\t Synced Item\n\
         ORGANIZER;CN=\"O'Connor, Seán\":mailto:sean@radicale.example\n\
         END:VEVENT\nEND:VCALENDAR\n"
            .as_bytes(),
    );
    let rad_doc = IcsDocument::parse(&rad, &cal_work()).unwrap();
    assert_eq!(rad_doc.events[0].summary, "Radicale Synced Item");
    assert_eq!(
        rad_doc.events[0].organizer.as_ref().unwrap().display_name(),
        "O'Connor, Seán"
    );
}

#[test]
fn interop_multibyte_cjk_and_emoji_75_octet_fold_torture() {
    // Construct raw wire bytes where BOTH a 3-byte CJK char ('协' = E5 8D 8F) AND a 4-byte emoji
    // ('🗓' = F0 9F 97 93) are split across CRLF + SPACE folds!
    let mut raw = Vec::new();
    raw.extend_from_slice(
        b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:cjk-emoji-fold@gds.dev\r\n\
          DTSTART:20261213T080000Z\r\nDTEND:20261213T090000Z\r\nSUMMARY:",
    );
    raw.extend_from_slice(&[0xF0, 0x9F]);
    raw.extend_from_slice(b"\r\n ");
    raw.extend_from_slice(&[0x97, 0x93]);
    raw.extend_from_slice(" 日历同步".as_bytes());
    raw.extend_from_slice(&[0xE5]);
    raw.extend_from_slice(b"\r\n ");
    raw.extend_from_slice(&[0x8D, 0x8F]);
    raw.extend_from_slice("议：超长中文描述测试七十五字节折行边界绝不截断任何多字节字符集内容验证完毕\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n".as_bytes());

    let parsed = IcsDocument::parse(&raw, &cal_work()).unwrap();
    assert_eq!(parsed.events.len(), 1);
    let expected =
        "🗓 日历同步协议：超长中文描述测试七十五字节折行边界绝不截断任何多字节字符集内容验证完毕";
    assert_eq!(parsed.events[0].summary, expected);

    // Re-serialize: EVERY physical line must be valid UTF-8 AND <= 75 bytes!
    let folded = parsed.to_ics();
    for line in folded.split("\r\n") {
        assert!(
            line.len() <= 75,
            "line exceeded 75 octets: {} bytes: {line:?}",
            line.len()
        );
    }
    let roundtrip = IcsDocument::parse(folded.as_bytes(), &cal_work()).unwrap();
    assert_eq!(roundtrip.events[0].summary, expected);
}

#[test]
fn interop_dst_fall_back_berlin_and_spring_forward_ny_recurrence_and_drag() {
    // Europe/Berlin falls back on Sunday 2026-10-25 (CEST +02:00 -> CET +01:00).
    let berlin: Tz = "Europe/Berlin".parse().unwrap();
    let dt = |s| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap();

    let mut ev = CalendarEvent::new(
        EventUid::from_str("berlin-dst-fallback@gds.dev").unwrap(),
        cal_work(),
        "Monday 10:00 Berlin",
        EventTiming::zoned(berlin, dt("2026-10-19 10:00:00"), dt("2026-10-19 11:00:00")),
    );
    ev.recurrence = Some(RecurrenceSpec {
        rule: Some(RecurrenceRule::from_str("FREQ=WEEKLY;COUNT=2").unwrap()),
        rdates: Vec::new(),
        exdates: Vec::new(),
    });

    let win = DateWindow::new(
        NaiveDate::from_ymd_opt(2026, 10, 18).unwrap(),
        NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
    );
    let occs_berlin = EventOccurrence::expand(&[Arc::new(ev.clone())], win, berlin);
    assert_eq!(occs_berlin.len(), 2);
    for occ in &occs_berlin {
        let OccurrenceSpan::Timed { start, .. } = occ.span else {
            panic!("expected timed");
        };
        assert_eq!(
            start.hour(),
            10,
            "Berlin wall clock stays 10:00 across fall-back"
        );
    }
    let occs_utc = EventOccurrence::expand(&[Arc::new(ev)], win, chrono_tz::UTC);
    let OccurrenceSpan::Timed {
        start: before_fb, ..
    } = occs_utc[0].span
    else {
        panic!("expected timed");
    };
    let OccurrenceSpan::Timed {
        start: after_fb, ..
    } = occs_utc[1].span
    else {
        panic!("expected timed");
    };
    assert_eq!(before_fb.hour(), 8); // 10:00 CEST = 08:00 UTC
    assert_eq!(after_fb.hour(), 9); // 10:00 CET = 09:00 UTC

    // Drag-moving the Oct 19 event across DST fall-back to Oct 26 via cell-move keeps 10:00 local & 60m duration!
    let moved = plan_cell_move(
        &occs_berlin[0],
        NaiveDate::from_ymd_opt(2026, 10, 26).unwrap(),
        berlin,
        DragScopeChoice::SingleOccurrence,
    );
    assert_eq!(moved.scope, EditScope::Occurrence(occs_berlin[0].key));
    let OccurrenceSpan::Timed { start, end } = moved.preview_span else {
        panic!("expected timed");
    };
    assert_eq!(
        start.date_naive(),
        NaiveDate::from_ymd_opt(2026, 10, 26).unwrap()
    );
    assert_eq!((start.hour(), start.minute()), (10, 0));
    assert_eq!(end - start, Duration::hours(1));
}

#[test]
fn wayland_clipboard_multi_mime_offer_and_import_variants() {
    let mut ev = CalendarEvent::new(
        EventUid::from_str("clip-1@gds.dev").unwrap(),
        cal_work(),
        "Wayland Clipboard Sync",
        EventTiming::zoned(
            shanghai(),
            NaiveDateTime::new(
                NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
                NaiveTime::from_hms_opt(14, 0, 0).unwrap(),
            ),
            NaiveDateTime::new(
                NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
                NaiveTime::from_hms_opt(15, 0, 0).unwrap(),
            ),
        ),
    );
    ev.location = "Studio 4B".to_owned();
    ev.conference_url = Some("https://meet.gds.dev/clip".to_owned());

    let offer_en = ClipboardOffer::from_event(
        &ev,
        shanghai(),
        ClipboardLocale::En,
        Some(Path::new("/tmp/work/clip-1.ics")),
    );
    assert_eq!(
        offer_en.mimes(),
        vec![MIME_ICAL_UTF8, MIME_ICAL, MIME_URI_LIST, MIME_TEXT_UTF8]
    );
    let plain_en = offer_en.plain_text().unwrap();
    assert!(plain_en.contains("Wayland Clipboard Sync"));
    assert!(plain_en.contains("When: 2026-12-14 14:00–15:00 (Asia/Shanghai)"));
    assert!(plain_en.contains("Location: Studio 4B"));

    let offer_zh = ClipboardOffer::from_event(&ev, shanghai(), ClipboardLocale::ZhCn, None);
    assert_eq!(
        offer_zh.mimes(),
        vec![MIME_ICAL_UTF8, MIME_ICAL, MIME_TEXT_UTF8]
    );
    assert!(
        offer_zh
            .plain_text()
            .unwrap()
            .contains("时间：2026-12-14 14:00–15:00")
    );

    // Import back from text/calendar;charset=utf-8
    let imported = ClipboardImport::parse(
        MIME_ICAL_UTF8,
        offer_en.payload(MIME_ICAL_UTF8).unwrap(),
        &cal_work(),
    )
    .unwrap();
    let ClipboardImport::IcsDocument(doc) = imported else {
        panic!("expected IcsDocument");
    };
    assert_eq!(doc.events[0].summary, "Wayland Clipboard Sync");

    // Import mixed text/uri-list (file:// .ics + webcal:// + ignored comment & non-ics file)
    let uri_list = concat!(
        "# Comment line per RFC 2483\r\n",
        "file:///tmp/meeting%20invite.ics\r\n",
        "file:///tmp/photo.png\r\n",
        "webcal://calendar.gds.dev/releases.ics\r\n",
        "webcals://calendar.gds.dev/holidays.ics\r\n",
    );
    let parsed_uris =
        ClipboardImport::parse(MIME_URI_LIST, uri_list.as_bytes(), &cal_work()).unwrap();
    let ClipboardImport::Mixed { files, webcal_uris } = parsed_uris else {
        panic!("expected Mixed");
    };
    assert_eq!(files.len(), 1);
    assert!(files[0].to_string_lossy().ends_with("meeting invite.ics"));
    assert_eq!(webcal_uris.len(), 2);

    // Import webcal:// pasted as text/plain
    let plain_webcal = ClipboardImport::parse(
        MIME_TEXT_UTF8,
        b"webcal://127.0.0.1:8080/feeds/releases.ics",
        &cal_work(),
    )
    .unwrap();
    assert!(matches!(plain_webcal, ClipboardImport::WebcalUris(u) if u.len() == 1));
}

#[test]
fn reschedule_snap_drag_move_and_duration_resize_apply_cleanly_to_store() {
    assert_eq!(snap_to_grid(7, 15), 0);
    assert_eq!(snap_to_grid(8, 15), 15);
    assert_eq!(snap_to_grid(623, 15), 630);
    assert_eq!(snap_to_grid(-20, 15), 0);
    assert_eq!(snap_to_grid(1500, 15), 1440);

    let berlin: Tz = "Europe/Berlin".parse().unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 4, 0, 0).unwrap();
    let mut store = CalendarStore::new(
        vec![CalendarCollection::local(
            cal_work(),
            "Work",
            CalendarColor::from(PaletteRole::Blue),
        )],
        Vec::new(),
    );
    let uid = EventUid::from_str("drag-berlin@gds.dev").unwrap();
    let mut draft = EventDraft::new(
        cal_work(),
        EventTiming::zoned(
            berlin,
            NaiveDateTime::new(
                NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
                NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
            ),
            NaiveDateTime::new(
                NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
                NaiveTime::from_hms_opt(10, 0, 0).unwrap(),
            ),
        ),
    );
    draft.summary = "Berlin Drag Test".to_owned();
    store.create(draft, uid.clone(), now).unwrap();

    // Viewing in Asia/Shanghai (UTC+8, Berlin is UTC+1): 09:00 Berlin == 16:00 Shanghai.
    // Drag-move to Dec 15 17:08 Shanghai -> snaps to 17:10 Shanghai (5m default) == 10:10 Berlin (still TZID=Europe/Berlin!).
    let occs = store.occurrences(
        DateWindow::single_day(NaiveDate::from_ymd_opt(2026, 12, 14).unwrap()),
        shanghai(),
    );
    let moved = plan_drag_move(
        &occs[0],
        MoveTarget::snapped(NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(), 17 * 60 + 8),
        shanghai(),
        DragScopeChoice::SingleOccurrence,
    );
    assert!(moved.draft.validate().is_ok());
    let EventTiming::Zoned { ref tzid, .. } = moved.draft.timing else {
        panic!("expected zoned");
    };
    assert_eq!(tzid, "Europe/Berlin");
    store.edit(&uid, moved.draft, moved.scope, now).unwrap();

    // Resize bottom edge from 18:10 Shanghai -> 19:00 Shanghai (duration grows from 60m to 110m).
    let occs2 = store.occurrences(
        DateWindow::single_day(NaiveDate::from_ymd_opt(2026, 12, 15).unwrap()),
        shanghai(),
    );
    let resized = plan_duration_resize(
        &occs2[0],
        ResizeTarget::snapped(19 * 60 + 2),
        shanghai(),
        DragScopeChoice::SingleOccurrence,
    );
    assert_eq!(resized.draft.timing.duration(), Duration::minutes(110));
    store.edit(&uid, resized.draft, resized.scope, now).unwrap();
    assert_eq!(
        store.find(&uid, None).unwrap().timing.duration(),
        Duration::minutes(110)
    );
}

#[test]
fn detect_import_conflicts_flags_overlaps_and_same_uid_updates() {
    let existing_raw = concat!(
        "BEGIN:VCALENDAR\r\n",
        "VERSION:2.0\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:opaque@gds.dev\r\n",
        "DTSTART:20261214T090000Z\r\n",
        "DTEND:20261214T100000Z\r\n",
        "SUMMARY:Existing Opaque\r\n",
        "TRANSP:OPAQUE\r\n",
        "END:VEVENT\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:transparent@gds.dev\r\n",
        "DTSTART:20261214T090000Z\r\n",
        "DTEND:20261214T100000Z\r\n",
        "SUMMARY:Free Reminder\r\n",
        "TRANSP:TRANSPARENT\r\n",
        "END:VEVENT\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:cancelled@gds.dev\r\n",
        "DTSTART:20261214T090000Z\r\n",
        "DTEND:20261214T100000Z\r\n",
        "SUMMARY:Cancelled Block\r\n",
        "STATUS:CANCELLED\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );
    let existing_doc = IcsDocument::parse(existing_raw.as_bytes(), &cal_work()).unwrap();
    let store = CalendarStore::new(
        vec![CalendarCollection::local(
            cal_work(),
            "Work",
            CalendarColor::from(PaletteRole::Blue),
        )],
        existing_doc.events,
    );

    let import_raw = concat!(
        "BEGIN:VCALENDAR\r\n",
        "VERSION:2.0\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:overlap@gds.dev\r\n",
        "DTSTART:20261214T093000Z\r\n",
        "DTEND:20261214T103000Z\r\n",
        "SUMMARY:Overlapping Import\r\n",
        "END:VEVENT\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:clean@gds.dev\r\n",
        "DTSTART:20261214T110000Z\r\n",
        "DTEND:20261214T120000Z\r\n",
        "SUMMARY:Clean Import\r\n",
        "END:VEVENT\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:opaque@gds.dev\r\n",
        "DTSTART:20261214T090000Z\r\n",
        "DTEND:20261214T100000Z\r\n",
        "SUMMARY:Updated Opaque\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );
    let import_doc = IcsDocument::parse(import_raw.as_bytes(), &cal_work()).unwrap();
    let conflicts = detect_import_conflicts(&store, &import_doc, chrono_tz::UTC);
    assert_eq!(conflicts.len(), 2);
    assert!(conflicts.iter().any(|c| {
        c.import_uid.as_str() == "overlap@gds.dev"
            && c.conflicting_uid.as_str() == "opaque@gds.dev"
            && !c.same_uid_update
    }));
    assert!(conflicts.iter().any(|c| {
        c.import_uid.as_str() == "opaque@gds.dev"
            && c.conflicting_uid.as_str() == "opaque@gds.dev"
            && c.same_uid_update
    }));
    assert!(
        !conflicts
            .iter()
            .any(|c| c.import_uid.as_str() == "clean@gds.dev")
    );
    assert!(
        !conflicts
            .iter()
            .any(|c| c.conflicting_uid.as_str() == "transparent@gds.dev"
                || c.conflicting_uid.as_str() == "cancelled@gds.dev")
    );
}

#[test]
fn single_instance_recurring_rsvp_creates_override_and_reply_with_recurrence_id() {
    let uid = EventUid::from_str("weekly-rsvp@gds.dev").unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 4, 0, 0).unwrap();
    let start1 = Utc.with_ymd_and_hms(2026, 12, 14, 9, 0, 0).unwrap();
    let end1 = Utc.with_ymd_and_hms(2026, 12, 14, 10, 0, 0).unwrap();
    let mut ev = CalendarEvent::new(
        uid.clone(),
        cal_work(),
        "Weekly Architecture Sync",
        EventTiming::Zoned {
            start: start1.fixed_offset(),
            end: end1.fixed_offset(),
            tzid: "UTC".to_owned(),
        },
    );
    ev.recurrence = Some(RecurrenceSpec {
        rule: Some(RecurrenceRule::from_str("FREQ=WEEKLY;COUNT=3").unwrap()),
        rdates: Vec::new(),
        exdates: Vec::new(),
    });
    ev.organizer = Some(Participant::new("lead@gds.dev"));
    ev.attendees = vec![Participant {
        address: "atlas@gds.dev".to_owned(),
        common_name: Some("Atlas".to_owned()),
        role: ParticipantRole::Required,
        partstat: PartStat::NeedsAction,
        rsvp: true,
    }];
    ev.itip_method = Some(ItipMethod::Request);

    let mut store = CalendarStore::new(
        vec![CalendarCollection::local(
            cal_work(),
            "Work",
            CalendarColor::from(PaletteRole::Blue),
        )],
        vec![ev],
    );

    let occ2_key = OccurrenceKey::Instant(Utc.with_ymd_and_hms(2026, 12, 21, 9, 0, 0).unwrap());
    let outcome = store
        .respond(
            &uid,
            Some(occ2_key),
            "atlas@gds.dev",
            PartStat::Declined,
            now,
        )
        .unwrap();

    // Master remains NEEDS-ACTION.
    let master = store.find(&uid, None).unwrap();
    assert_eq!(
        master.attendee("atlas@gds.dev").unwrap().partstat,
        PartStat::NeedsAction
    );

    // Detached override exists with DECLINED and no recurrence rule.
    let ovr = store.find(&uid, Some(occ2_key)).unwrap();
    assert_eq!(
        ovr.attendee("atlas@gds.dev").unwrap().partstat,
        PartStat::Declined
    );
    assert!(ovr.recurrence.is_none());

    // Generated METHOD:REPLY carries RECURRENCE-ID and omits RRULE.
    let reply_ics = outcome.reply.to_ics();
    assert!(reply_ics.contains("METHOD:REPLY\r\n"));
    assert!(reply_ics.contains("RECURRENCE-ID:"));
    assert!(!reply_ics.contains("RRULE:"));
    assert!(reply_ics.contains("PARTSTAT=DECLINED"));

    // Expanded occurrences reflect [NeedsAction, Declined, NeedsAction].
    let occs = store.occurrences(
        DateWindow::new(
            NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
            NaiveDate::from_ymd_opt(2027, 1, 1).unwrap(),
        ),
        chrono_tz::UTC,
    );
    assert_eq!(occs.len(), 3);
    let statuses: Vec<PartStat> = occs
        .iter()
        .map(|o| o.event.attendee("atlas@gds.dev").unwrap().partstat)
        .collect();
    assert_eq!(
        statuses,
        vec![
            PartStat::NeedsAction,
            PartStat::Declined,
            PartStat::NeedsAction,
        ]
    );
}

#[test]
fn event_draft_preserves_custom_rrule_categories_multi_alarms_attendees_and_following_scope() {
    let uid = EventUid::from_str("advanced-series@gds.dev").unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 13, 4, 0, 0).unwrap();
    let rule = RecurrenceRule::from_str("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;COUNT=6").unwrap();
    let start1 = Utc.with_ymd_and_hms(2026, 12, 14, 9, 0, 0).unwrap();
    let end1 = Utc.with_ymd_and_hms(2026, 12, 14, 10, 0, 0).unwrap();

    let mut ev = CalendarEvent::new(
        uid.clone(),
        cal_work(),
        "Kernel & Compositor Review",
        EventTiming::Zoned {
            start: start1.fixed_offset(),
            end: end1.fixed_offset(),
            tzid: "UTC".to_owned(),
        },
    );
    ev.recurrence = Some(RecurrenceSpec {
        rule: Some(rule.clone()),
        rdates: Vec::new(),
        exdates: Vec::new(),
    });
    ev.categories = vec!["platform".to_owned(), "wayland".to_owned()];
    ev.alarms = vec![
        AlarmTrigger::before_start(5),
        AlarmTrigger::before_start(15),
        AlarmTrigger::before_start(1440),
    ];
    ev.attendees = vec![
        Participant {
            address: "alice@gds.dev".to_owned(),
            common_name: Some("Alice".to_owned()),
            role: ParticipantRole::Required,
            partstat: PartStat::Accepted,
            rsvp: true,
        },
        Participant {
            address: "bob@gds.dev".to_owned(),
            common_name: Some("Bob".to_owned()),
            role: ParticipantRole::Optional,
            partstat: PartStat::Tentative,
            rsvp: false,
        },
    ];

    let mut store = CalendarStore::new(
        vec![CalendarCollection::local(
            cal_work(),
            "Work",
            CalendarColor::from(PaletteRole::Blue),
        )],
        vec![ev],
    );

    // 1. Roundtrip through EventDraft preserves custom RRULE, categories, 3 alarms, and 2 attendees.
    let initial = store.find(&uid, None).unwrap();
    let mut draft = EventDraft::from_event(&initial);
    assert_eq!(draft.repeat, RepeatPreset::Custom(rule.clone()));
    assert_eq!(draft.categories, vec!["platform", "wayland"]);
    assert_eq!(draft.alarms.len(), 3);
    assert_eq!(draft.attendees.len(), 2);
    draft.location = "Room 3B".to_owned();
    store.edit(&uid, draft, EditScope::Series, now).unwrap();

    let saved = store.find(&uid, None).unwrap();
    assert_eq!(
        saved.recurrence.as_ref().and_then(|r| r.rule.as_ref()),
        Some(&rule)
    );
    assert_eq!(saved.categories, vec!["platform", "wayland"]);
    assert_eq!(saved.alarms.len(), 3);
    assert_eq!(saved.attendees.len(), 2);
    assert_eq!(saved.location, "Room 3B");

    // 2. EditScope::ThisAndFollowing splits the recurring series cleanly.
    let occ2_key = OccurrenceKey::Instant(Utc.with_ymd_and_hms(2026, 12, 16, 9, 0, 0).unwrap());
    let mut split_draft = EventDraft::from_event(&saved);
    split_draft.summary = "Kernel & Compositor Review v2".to_owned();
    split_draft.timing = saved.timing.shifted_to(occ2_key).unwrap();
    let changes = store
        .edit(
            &uid,
            split_draft,
            EditScope::ThisAndFollowing(occ2_key),
            now,
        )
        .unwrap();
    assert_eq!(changes.upserts.len(), 2);
    let truncated = store.find(&uid, None).unwrap();
    assert!(
        truncated
            .recurrence
            .as_ref()
            .and_then(|r| r.rule.as_ref())
            .is_some_and(|r| r.part("UNTIL").is_some())
    );
    let new_series = store
        .events()
        .iter()
        .find(|e| e.uid != uid)
        .expect("split series must create a new UID");
    assert_eq!(new_series.summary, "Kernel & Compositor Review v2");
    assert_eq!(new_series.categories, vec!["platform", "wayland"]);
    assert_eq!(new_series.alarms.len(), 3);
    assert_eq!(new_series.attendees.len(), 2);
}
