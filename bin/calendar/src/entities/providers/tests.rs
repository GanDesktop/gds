use std::collections::VecDeque;
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use chrono::{NaiveDate, Utc};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::super::ics::IcsDocument;
use super::super::model::{
    CalendarEvent, EditScope, EventDraft, EventTiming, EventUid, RecurrenceRule, RecurrenceSpec,
};
use super::super::recurrence::DateWindow;
use super::*;

#[derive(Debug, Clone)]
struct RecordedReq {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl RecordedReq {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone)]
struct MockResp {
    status: u16,
    etag: Option<String>,
    body: String,
}

impl MockResp {
    fn json(status: u16, body: serde_json::Value) -> Self {
        Self {
            status,
            etag: None,
            body: body.to_string(),
        }
    }

    fn with_etag(mut self, etag: &str) -> Self {
        self.etag = Some(etag.to_owned());
        self
    }

    fn empty(status: u16) -> Self {
        Self {
            status,
            etag: None,
            body: String::new(),
        }
    }
}

async fn spawn_mock_http(
    script: Vec<MockResp>,
) -> (
    String,
    Arc<Mutex<Vec<RecordedReq>>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let queue = Arc::new(Mutex::new(VecDeque::from(script)));
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let rec_srv = Arc::clone(&recorded);
    let handle = tokio::spawn(async move {
        loop {
            let next = { queue.lock().unwrap().pop_front() };
            let Some(resp) = next else {
                break;
            };
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_req(&mut stream).await;
            rec_srv.lock().unwrap().push(req);
            let mut wire = format!(
                "HTTP/1.1 {} Test\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
                resp.status,
                resp.body.len()
            );
            if let Some(etag) = resp.etag {
                wire.push_str(&format!("ETag: \"{etag}\"\r\n"));
            }
            wire.push_str("\r\n");
            wire.push_str(&resp.body);
            stream.write_all(wire.as_bytes()).await.unwrap();
            stream.flush().await.unwrap();
        }
    });
    (
        format!("http://127.0.0.1:{}", addr.port()),
        recorded,
        handle,
    )
}

async fn read_req(stream: &mut TcpStream) -> RecordedReq {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    let head_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let n = stream.read(&mut chunk).await.unwrap();
        assert!(n > 0, "unexpected EOF reading mock request headers");
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap().to_owned();
    let target = parts.next().unwrap().to_owned();
    let mut headers = Vec::new();
    let mut content_len = 0_usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_owned();
            let val = v.trim().to_owned();
            if key.eq_ignore_ascii_case("content-length") {
                content_len = val.parse().unwrap_or(0);
            }
            headers.push((key, val));
        }
    }
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut chunk).await.unwrap();
        assert!(n > 0, "unexpected EOF reading mock request body");
        body.extend_from_slice(&chunk[..n]);
    }
    RecordedReq {
        method,
        target,
        headers,
        body: String::from_utf8_lossy(&body[..content_len]).into_owned(),
    }
}

#[tokio::test]
async fn google_calendar_sync_token_410_push_conflict_and_rscale_fallback() {
    let (base, recorded, srv) = spawn_mock_http(vec![
        // 1. list_calendars
        MockResp::json(
            200,
            json!({
                "items": [{
                    "id": "primary@group",
                    "summary": "Personal",
                    "backgroundColor": "#3B82F6",
                    "accessRole": "owner",
                    "primary": true
                }]
            }),
        ),
        // 2. initial pull page 1
        MockResp::json(
            200,
            json!({
                "items": [{
                    "id": "g-ev-1",
                    "etag": "\"e1\"",
                    "iCalUID": "uid-1@example.com",
                    "status": "confirmed",
                    "summary": "Sprint Kickoff",
                    "start": {"dateTime": "2026-12-21T10:00:00Z", "timeZone": "UTC"},
                    "end": {"dateTime": "2026-12-21T11:00:00Z", "timeZone": "UTC"},
                    "hangoutLink": "https://meet.google.com/abc",
                    "attendees": [{"email": "bob@example.com", "displayName": "Bob", "responseStatus": "accepted"}]
                }],
                "nextPageToken": "page-2"
            }),
        ),
        // 3. initial pull page 2
        MockResp::json(
            200,
            json!({
                "items": [{
                    "id": "g-ev-2",
                    "etag": "\"e2\"",
                    "iCalUID": "uid-2@example.com",
                    "status": "confirmed",
                    "summary": "Release Day",
                    "start": {"date": "2026-12-22"},
                    "end": {"date": "2026-12-23"}
                }],
                "nextSyncToken": "sync-tok-1"
            }),
        ),
        // 4. incremental pull: update uid-1 + cancel uid-2
        MockResp::json(
            200,
            json!({
                "items": [
                    {
                        "id": "g-ev-1",
                        "etag": "\"e1-v2\"",
                        "iCalUID": "uid-1@example.com",
                        "status": "confirmed",
                        "summary": "Sprint Kickoff (Moved)",
                        "start": {"dateTime": "2026-12-21T12:00:00Z", "timeZone": "UTC"},
                        "end": {"dateTime": "2026-12-21T13:00:00Z", "timeZone": "UTC"}
                    },
                    {
                        "id": "g-ev-2",
                        "etag": "\"e2-del\"",
                        "iCalUID": "uid-2@example.com",
                        "status": "cancelled"
                    }
                ],
                "nextSyncToken": "sync-tok-2"
            }),
        ),
        // 5. 410 Gone on stale syncToken
        MockResp::empty(410),
        // 6. automatic full resync returning new remote edit for uid-1 (conflicts with local edit)
        MockResp::json(
            200,
            json!({
                "items": [{
                    "id": "g-ev-1",
                    "etag": "\"e1-v3\"",
                    "iCalUID": "uid-1@example.com",
                    "status": "confirmed",
                    "summary": "Remote Conflict Title",
                    "start": {"dateTime": "2026-12-21T12:00:00Z", "timeZone": "UTC"},
                    "end": {"dateTime": "2026-12-21T13:00:00Z", "timeZone": "UTC"}
                }],
                "nextSyncToken": "sync-tok-3"
            }),
        ),
        // 7. POST local Chinese lunar RFC 7529 event
        MockResp::json(201, json!({"id": "g-lunar-1", "etag": "\"e-lunar\""})),
        // 8. Next sync: remote still has uid-1 at e1-v3 (stays conflicted), local deletion pushes DELETE for lunar event
        MockResp::json(
            200,
            json!({
                "items": [{
                    "id": "g-ev-1",
                    "etag": "\"e1-v3\"",
                    "iCalUID": "uid-1@example.com",
                    "status": "confirmed",
                    "summary": "Remote Conflict Title",
                    "start": {"dateTime": "2026-12-21T12:00:00Z", "timeZone": "UTC"},
                    "end": {"dateTime": "2026-12-21T13:00:00Z", "timeZone": "UTC"}
                }],
                "nextSyncToken": "sync-tok-4"
            }),
        ),
        // 9. DELETE lunar event
        MockResp::empty(204),
    ])
    .await;

    let client = GoogleCalendarClient::with_base_and_tls(&base, None);
    let cals = client.list_calendars("tok-google").await.unwrap();
    assert_eq!(cals.len(), 1);
    let remote = &cals[0];
    assert!(remote.is_primary);
    assert!(!remote.read_only);

    let mut store = CalendarStore::default();
    let mut state = CloudSyncState::default();

    // Pass 1: paginated initial pull
    let r1 = client
        .sync_calendar("tok-google", remote, &mut store, None, &mut state)
        .await
        .unwrap();
    assert_eq!(r1.pulled, 2);
    assert_eq!(
        state.collections[remote.slug.as_str()]
            .sync_token
            .as_deref(),
        Some("sync-tok-1")
    );

    // Pass 2: incremental syncToken pull (update + cancelled tombstone)
    let r2 = client
        .sync_calendar("tok-google", remote, &mut store, None, &mut state)
        .await
        .unwrap();
    assert_eq!(r2.pulled, 1);
    assert_eq!(r2.deleted_local, 1);
    let uid1 = EventUid::from_str("uid-1@example.com").unwrap();
    assert_eq!(
        store.find(&uid1, None).unwrap().summary,
        "Sprint Kickoff (Moved)"
    );
    assert!(
        store
            .find(&EventUid::from_str("uid-2@example.com").unwrap(), None)
            .is_none()
    );

    // Locally edit uid-1 and add a Chinese lunar RFC 7529 recurring event.
    let ev1 = store.find(&uid1, None).unwrap();
    let mut draft = EventDraft::new(remote.slug.clone(), ev1.timing.clone());
    draft.summary = "Local Dirty Title".to_owned();
    store
        .edit(&uid1, draft, EditScope::Series, Utc::now())
        .unwrap();

    let lunar_uid = EventUid::from_str("mid-autumn@example.com").unwrap();
    let mut lunar = CalendarEvent::new(
        lunar_uid.clone(),
        remote.slug.clone(),
        "Mid-Autumn Festival",
        EventTiming::AllDay {
            start: NaiveDate::from_ymd_opt(2026, 9, 25).unwrap(),
            end_exclusive: NaiveDate::from_ymd_opt(2026, 9, 26).unwrap(),
        },
    );
    lunar.recurrence = Some(RecurrenceSpec {
        rule: Some(
            RecurrenceRule::from_str("RSCALE=CHINESE;FREQ=YEARLY;BYMONTH=8;BYMONTHDAY=15").unwrap(),
        ),
        rdates: Vec::new(),
        exdates: Vec::new(),
    });
    store
        .import(IcsDocument::new(None, vec![lunar]), &remote.slug)
        .unwrap();

    // Pass 3: 410 recovery -> conflict on uid-1 (local kept!) + POST lunar event with RDATE fallback
    let r3 = client
        .sync_calendar("tok-google", remote, &mut store, None, &mut state)
        .await
        .unwrap();
    assert_eq!(r3.conflicts.len(), 1);
    assert_eq!(r3.conflicts[0].uid, uid1);
    assert_eq!(
        store.find(&uid1, None).unwrap().summary,
        "Local Dirty Title"
    );
    assert_eq!(r3.pushed, 1);

    // Pass 4: delete lunar locally and sync -> pushes DELETE.
    store
        .delete(&lunar_uid, EditScope::Series, Utc::now())
        .unwrap();
    let r4 = client
        .sync_calendar("tok-google", remote, &mut store, None, &mut state)
        .await
        .unwrap();
    assert_eq!(r4.deleted_remote, 1);

    srv.await.unwrap();
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs[0].header("authorization"), Some("Bearer tok-google"));
    assert!(reqs[1].target.contains("singleEvents=false"));
    assert!(reqs[2].target.contains("pageToken=page-2"));
    assert!(reqs[3].target.contains("syncToken=sync-tok-1"));
    assert!(reqs[4].target.contains("syncToken=sync-tok-2"));
    assert!(reqs[5].target.contains("singleEvents=false"));

    // Verify RFC 7529 fallback sent concrete Gregorian RDATEs and NEVER sent RSCALE=CHINESE.
    assert_eq!(reqs[6].method, "POST");
    assert!(reqs[6].body.contains("RDATE"), "body was: {}", reqs[6].body);
    assert!(
        !reqs[6].body.contains("RSCALE=CHINESE"),
        "body must not leak RSCALE=CHINESE: {}",
        reqs[6].body
    );

    assert_eq!(reqs[8].method, "DELETE");
    assert!(reqs[8].target.ends_with("/events/g-lunar-1"));
    assert_eq!(reqs[8].header("if-match"), Some("\"e-lunar\""));
}

#[tokio::test]
async fn microsoft_graph_delta_link_pull_push_delete_and_410_recovery() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://127.0.0.1:{}", addr.port());
    let next_link = format!("{base}/me/calendars/ms-cal-1/calendarView/delta?skiptoken=p2");
    let delta1 = format!("{base}/me/calendars/ms-cal-1/calendarView/delta?deltatoken=d1");
    let delta2 = format!("{base}/me/calendars/ms-cal-1/calendarView/delta?deltatoken=d2");
    let delta3 = format!("{base}/me/calendars/ms-cal-1/calendarView/delta?deltatoken=d3");
    let delta4 = format!("{base}/me/calendars/ms-cal-1/calendarView/delta?deltatoken=d4");

    let script = VecDeque::from(vec![
        MockResp::json(
            200,
            json!({"value": [{"id": "ms-cal-1", "name": "Work", "hexColor": "#14B8A6", "canEdit": true, "isDefaultCalendar": true}]}),
        ),
        MockResp::json(
            200,
            json!({
                "value": [{
                    "id": "ms-ev-1",
                    "@odata.etag": "W/\"m1\"",
                    "iCalUId": "ms-uid-1@example.com",
                    "subject": "Design Review",
                    "body": {"contentType": "text", "content": "Bring mockups"},
                    "location": {"displayName": "Room 42"},
                    "isAllDay": false,
                    "start": {"dateTime": "2026-12-21T10:00:00.0000000", "timeZone": "China Standard Time"},
                    "end": {"dateTime": "2026-12-21T11:00:00.0000000", "timeZone": "China Standard Time"},
                    "onlineMeeting": {"joinUrl": "https://teams.microsoft.com/l/meetup"},
                    "attendees": [{"emailAddress": {"address": "alice@corp.example", "name": "Alice"}, "status": {"response": "tentativelyAccepted"}}]
                }],
                "@odata.nextLink": next_link
            }),
        ),
        MockResp::json(
            200,
            json!({
                "value": [{
                    "id": "ms-ev-2",
                    "changeKey": "m2",
                    "iCalUId": "ms-uid-2@example.com",
                    "subject": "Company Holiday",
                    "isAllDay": true,
                    "start": {"dateTime": "2026-12-25T00:00:00.0000000", "timeZone": "UTC"},
                    "end": {"dateTime": "2026-12-26T00:00:00.0000000", "timeZone": "UTC"}
                }],
                "@odata.deltaLink": delta1
            }),
        ),
        MockResp::json(
            200,
            json!({
                "value": [
                    {
                        "id": "ms-ev-1",
                        "@odata.etag": "W/\"m1-v2\"",
                        "iCalUId": "ms-uid-1@example.com",
                        "subject": "Design Review v2",
                        "isAllDay": false,
                        "start": {"dateTime": "2026-12-21T10:00:00.0000000", "timeZone": "China Standard Time"},
                        "end": {"dateTime": "2026-12-21T11:00:00.0000000", "timeZone": "China Standard Time"}
                    },
                    {"id": "ms-ev-2", "@removed": {"reason": "deleted"}}
                ],
                "@odata.deltaLink": delta2
            }),
        ),
        MockResp::empty(410),
        MockResp::json(200, json!({"value": [], "@odata.deltaLink": delta3})),
        MockResp::empty(412).with_etag("m1-remote"),
        MockResp::json(201, json!({"id": "ms-new-1", "@odata.etag": "W/\"m-new\""})),
        MockResp::json(
            200,
            json!({
                "value": [{
                    "id": "ms-ev-1",
                    "@odata.etag": "W/\"m1-v3\"",
                    "iCalUId": "ms-uid-1@example.com",
                    "subject": "Design Review Remote Clash",
                    "isAllDay": false,
                    "start": {"dateTime": "2026-12-21T10:00:00.0000000", "timeZone": "China Standard Time"},
                    "end": {"dateTime": "2026-12-21T11:00:00.0000000", "timeZone": "China Standard Time"}
                }],
                "@odata.deltaLink": delta4
            }),
        ),
        MockResp::empty(204),
    ]);

    let recorded = Arc::new(Mutex::new(Vec::new()));
    let rec_srv = Arc::clone(&recorded);
    let handle = tokio::spawn(async move {
        let mut q = script;
        while let Some(resp) = q.pop_front() {
            let (mut stream, _) = listener.accept().await.unwrap();
            let req = read_req(&mut stream).await;
            rec_srv.lock().unwrap().push(req);
            let mut wire = format!(
                "HTTP/1.1 {} Test\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
                resp.status,
                resp.body.len()
            );
            if let Some(etag) = resp.etag {
                wire.push_str(&format!("ETag: \"{etag}\"\r\n"));
            }
            wire.push_str("\r\n");
            wire.push_str(&resp.body);
            stream.write_all(wire.as_bytes()).await.unwrap();
            stream.flush().await.unwrap();
        }
    });

    let client = MicrosoftGraphClient::with_base_and_tls(&base, None);
    let cals = client.list_calendars("tok-ms").await.unwrap();
    assert_eq!(cals.len(), 1);
    let remote = &cals[0];
    let window = DateWindow::new(
        NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
        NaiveDate::from_ymd_opt(2027, 1, 1).unwrap(),
    );
    let mut store = CalendarStore::default();
    let mut state = CloudSyncState::default();

    // Pass 1: paginated initial delta
    let r1 = client
        .sync_calendar("tok-ms", remote, window, &mut store, None, &mut state)
        .await
        .unwrap();
    assert_eq!(r1.pulled, 2);
    assert_eq!(
        state.collections[remote.slug.as_str()]
            .delta_link
            .as_deref(),
        Some(delta1.as_str())
    );
    let uid1 = EventUid::from_str("ms-uid-1@example.com").unwrap();
    let ev1 = store.find(&uid1, None).unwrap();
    assert_eq!(ev1.timing.zone(), Some(chrono_tz::Asia::Shanghai));

    // Pass 2: incremental delta (update + @removed tombstone)
    let r2 = client
        .sync_calendar("tok-ms", remote, window, &mut store, None, &mut state)
        .await
        .unwrap();
    assert_eq!(r2.pulled, 1);
    assert_eq!(r2.deleted_local, 1);
    assert_eq!(store.find(&uid1, None).unwrap().summary, "Design Review v2");
    assert!(
        store
            .find(&EventUid::from_str("ms-uid-2@example.com").unwrap(), None)
            .is_none()
    );

    // Locally edit ms-ev-1 (will 412 on PATCH) and create a brand-new local event (POST).
    let mut edit_draft = EventDraft::new(remote.slug.clone(), ev1.timing.clone());
    edit_draft.summary = "Local Edit Clash".to_owned();
    store
        .edit(&uid1, edit_draft, EditScope::Series, Utc::now())
        .unwrap();
    let new_uid = EventUid::from_str("ms-z-local-new@example.com").unwrap();
    let mut new_draft = EventDraft::new(remote.slug.clone(), ev1.timing.clone());
    new_draft.summary = "New Local Event".to_owned();
    store
        .create(new_draft, new_uid.clone(), Utc::now())
        .unwrap();

    // Pass 3: 410 recovery + PATCH 412 conflict + POST create
    let r3 = client
        .sync_calendar("tok-ms", remote, window, &mut store, None, &mut state)
        .await
        .unwrap();
    assert_eq!(r3.conflicts.len(), 1);
    assert_eq!(r3.conflicts[0].uid, uid1);
    assert_eq!(r3.conflicts[0].remote_etag.as_deref(), Some("m1-remote"));
    assert_eq!(r3.pushed, 1);

    // Pass 4: delete newly created event locally -> DELETE pushed
    store
        .delete(&new_uid, EditScope::Series, Utc::now())
        .unwrap();
    let r4 = client
        .sync_calendar("tok-ms", remote, window, &mut store, None, &mut state)
        .await
        .unwrap();
    assert_eq!(r4.deleted_remote, 1);

    handle.await.unwrap();
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs[0].header("authorization"), Some("Bearer tok-ms"));
    assert!(
        reqs[1]
            .target
            .contains("/calendarView/delta?startDateTime=")
    );
    assert_eq!(reqs[1].header("prefer"), Some("odata.maxpagesize=100"));
    assert!(reqs[2].target.contains("skiptoken=p2"));
    assert!(reqs[3].target.contains("deltatoken=d1"));
    assert!(reqs[4].target.contains("deltatoken=d2"));
    assert!(
        reqs[5]
            .target
            .contains("/calendarView/delta?startDateTime=")
    );
    assert_eq!(reqs[6].method, "PATCH");
    assert_eq!(reqs[6].header("if-match"), Some("\"m1-v2\""));
    assert_eq!(reqs[7].method, "POST");
    assert_eq!(reqs[9].method, "DELETE");
    assert!(reqs[9].target.ends_with("/events/ms-new-1"));
    assert_eq!(reqs[9].header("if-match"), Some("\"m-new\""));
}
