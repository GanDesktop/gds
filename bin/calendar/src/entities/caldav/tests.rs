use super::super::ics::IcsDocument;
use super::super::model::{
    CalendarCollection, CalendarColor, CalendarEvent, CalendarId, EditScope, EventDraft,
    EventTiming, EventUid, PaletteRole,
};
use super::super::recurrence::DateWindow;
use super::super::store::CalendarStore;
use super::super::vdir::VdirRepository;
use super::*;
use chrono::{NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use std::str::FromStr;
use tokio::sync::oneshot;

fn shanghai() -> Tz {
    "Asia/Shanghai".parse().unwrap()
}

fn dec(day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, day).unwrap()
}

fn sample_event(cal: &CalendarId, uid: &str, summary: &str, day: u32, hour: u32) -> CalendarEvent {
    CalendarEvent::new(
        EventUid::from_str(uid).unwrap(),
        cal.clone(),
        summary,
        EventTiming::zoned(
            shanghai(),
            NaiveDateTime::new(dec(day), NaiveTime::from_hms_opt(hour, 0, 0).unwrap()),
            NaiveDateTime::new(dec(day), NaiveTime::from_hms_opt(hour + 1, 0, 0).unwrap()),
        ),
    )
}

#[tokio::test]
async fn full_caldav_discovery_two_way_sync_conflict_detection_and_webcal_roundtrip() {
    let work_id = CalendarId::from_str("work").unwrap();
    let work_col = CalendarCollection::local(
        work_id.clone(),
        "Work Remote",
        CalendarColor::from(PaletteRole::Blue),
    );
    let initial_ev = sample_event(&work_id, "remote-standup@gds.dev", "Remote Standup", 14, 9);
    let second_ev = sample_event(&work_id, "remote-review@gds.dev", "Remote Review", 16, 14);

    let server = LoopbackCalDavServer::bind(vec![work_col], vec![initial_ev, second_ev])
        .await
        .unwrap();
    let handle = server.handle();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();

    let client_flow = async {
        let account = CalDavAccount {
            base_url: handle.base_url(),
            credentials: Some(CalDavCredentials {
                username: "atlas".to_owned(),
                password: "demo-token".to_owned(),
            }),
        };
        let client = CalDavClient::new();

        // 1. RFC 6764 discovery: /.well-known/caldav -> principal -> calendar-home-set -> collections
        let home_url = client
            .discover_calendar_home_from_well_known(&account)
            .await
            .unwrap();
        assert!(home_url.ends_with("/dav/calendars/atlas/"));

        let collections = client.list_collections(&account, &home_url).await.unwrap();
        assert_eq!(collections.len(), 1);
        let remote_work = &collections[0];
        assert_eq!(remote_work.slug, work_id);
        assert_eq!(remote_work.display_name, "Work Remote");

        // 2. RFC 4791 calendar-query with time-range filter
        let col_url = format!("{}{}", handle.base_url(), remote_work.href);
        let queried = client
            .query_calendar(&account, &col_url, Some(DateWindow::new(dec(14), dec(15))))
            .await
            .unwrap();
        assert_eq!(queried.len(), 1);
        assert!(queried[0].ics_raw.contains("Remote Standup"));

        // 3. Initial two-way sync into an empty local CalendarStore + VdirRepository
        let temp = tempfile::tempdir().unwrap();
        let mut vdir = VdirRepository::new(temp.path().join("vdir"));
        let state_path = temp.path().join("caldav-state.json");
        let mut store = CalendarStore::default();
        let mut sync_state = CalDavSyncState::load(&state_path).unwrap();
        let engine = CalDavSyncEngine::new(client.clone());

        let r1 = engine
            .sync_collection(
                &account,
                remote_work,
                &mut store,
                Some(&mut vdir),
                &mut sync_state,
            )
            .await
            .unwrap();
        assert_eq!(r1.pulled, 2);
        assert_eq!(r1.pushed, 0);
        assert!(r1.conflicts.is_empty());
        assert!(r1.sync_token.is_some());
        sync_state.save(&state_path).unwrap();
        assert_eq!(CalDavSyncState::load(&state_path).unwrap(), sync_state);

        // Verify vdir persisted the pulled collection & events
        let reloaded = VdirRepository::new(temp.path().join("vdir"))
            .load()
            .unwrap();
        assert_eq!(reloaded.store.events().len(), 2);

        // 4. Local create -> push via PUT (If-None-Match: *)
        let now = Utc.with_ymd_and_hms(2026, 12, 13, 6, 0, 0).unwrap();
        let local_uid = EventUid::from_str("local-new-sync@gds.dev").unwrap();
        let mut draft = EventDraft::new(
            work_id.clone(),
            EventTiming::zoned(
                shanghai(),
                NaiveDateTime::new(dec(15), NaiveTime::from_hms_opt(11, 0, 0).unwrap()),
                NaiveDateTime::new(dec(15), NaiveTime::from_hms_opt(12, 0, 0).unwrap()),
            ),
        );
        draft.summary = "Local Created Meeting".to_owned();
        let create_changes = store.create(draft, local_uid.clone(), now).unwrap();
        vdir.persist(&store, &create_changes).unwrap();

        let r2 = engine
            .sync_collection(
                &account,
                remote_work,
                &mut store,
                Some(&mut vdir),
                &mut sync_state,
            )
            .await
            .unwrap();
        assert_eq!(r2.pushed, 1);
        assert_eq!(r2.pulled, 0);
        assert!(r2.conflicts.is_empty());

        // 5. Remote edits `remote-standup@gds.dev` -> incremental RFC 6578 sync pulls ONLY it!
        let standup_uid = EventUid::from_str("remote-standup@gds.dev").unwrap();
        let edited_remote = sample_event(
            &work_id,
            "remote-standup@gds.dev",
            "Remote Standup (Updated)",
            14,
            10,
        );
        let new_etag = handle
            .mutate_remote_event(
                "work",
                &standup_uid,
                IcsDocument::new(None, vec![edited_remote]).to_ics(),
            )
            .unwrap();
        assert!(!new_etag.is_empty());

        let r3 = engine
            .sync_collection(
                &account,
                remote_work,
                &mut store,
                Some(&mut vdir),
                &mut sync_state,
            )
            .await
            .unwrap();
        assert_eq!(r3.pulled, 1);
        assert_eq!(r3.pushed, 0);
        assert_eq!(
            store.find(&standup_uid, None).unwrap().summary,
            "Remote Standup (Updated)"
        );

        // 6. Concurrent local AND remote edit on `remote-review@gds.dev` -> SyncConflict!
        let review_uid = EventUid::from_str("remote-review@gds.dev").unwrap();
        let mut local_edit = EventDraft::from_event(&store.find(&review_uid, None).unwrap());
        local_edit.summary = "Local Conflicting Edit".to_owned();
        store
            .edit(&review_uid, local_edit, EditScope::Series, now)
            .unwrap();

        let remote_conflict = sample_event(
            &work_id,
            "remote-review@gds.dev",
            "Remote Conflicting Edit",
            16,
            15,
        );
        let _ = handle.mutate_remote_event(
            "work",
            &review_uid,
            IcsDocument::new(None, vec![remote_conflict]).to_ics(),
        );

        let r4 = engine
            .sync_collection(
                &account,
                remote_work,
                &mut store,
                Some(&mut vdir),
                &mut sync_state,
            )
            .await
            .unwrap();
        assert_eq!(r4.conflicts.len(), 1);
        assert_eq!(r4.conflicts[0].uid, review_uid);
        // Local edit is preserved instead of silently clobbered!
        assert_eq!(
            store.find(&review_uid, None).unwrap().summary,
            "Local Conflicting Edit"
        );

        // 7. Remote deletion via RFC 6578 tombstone + Local deletion pushed via DELETE If-Match!
        assert!(handle.delete_remote_event("work", &standup_uid));
        store.delete(&local_uid, EditScope::Series, now).unwrap();

        let r5 = engine
            .sync_collection(
                &account,
                remote_work,
                &mut store,
                Some(&mut vdir),
                &mut sync_state,
            )
            .await
            .unwrap();
        assert_eq!(r5.deleted_local, 1);
        assert_eq!(r5.deleted_remote, 1);
        assert!(store.find(&standup_uid, None).is_none());

        // 8. Expired sync-token automatically falls back to full sync without error!
        sync_state.collections.get_mut("work").unwrap().sync_token =
            Some("urn:gds:sync:work:999999".to_owned());
        let r6 = engine
            .sync_collection(
                &account,
                remote_work,
                &mut store,
                Some(&mut vdir),
                &mut sync_state,
            )
            .await
            .unwrap();
        assert!(r6.sync_token.is_some());

        // 9. webcal:// subscription endpoint fetches GDS Release Milestones!
        let releases_cal = CalendarId::from_str("releases").unwrap();
        let feed = client
            .fetch_webcal_feed(&handle.webcal_feed_url(), &releases_cal)
            .await
            .unwrap();
        assert_eq!(feed.name.as_deref(), Some("GDS Release Milestones"));
        assert_eq!(feed.events.len(), 2);

        let _ = shutdown_tx.send(());
    };

    let (server_res, ()) = tokio::join!(server.serve(shutdown_rx), client_flow);
    server_res.unwrap();
}

#[tokio::test]
async fn mkcalendar_creates_remote_collection_and_syncs_new_events() {
    let server = LoopbackCalDavServer::bind(Vec::new(), Vec::new())
        .await
        .unwrap();
    let handle = server.handle();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();

    let client_flow = async {
        let account = CalDavAccount {
            base_url: handle.base_url(),
            credentials: None,
        };
        let client = CalDavClient::new();
        let home = client
            .discover_calendar_home_from_well_known(&account)
            .await
            .unwrap();

        let design_id = CalendarId::from_str("design-ops").unwrap();
        let mut design_col = CalendarCollection::local(
            design_id.clone(),
            "Design Ops",
            CalendarColor::from(PaletteRole::Purple),
        );
        design_col.description = "Visual language critiques & icon reviews".to_owned();

        // 1. MKCALENDAR creates the collection remotely
        let created = client
            .mkcalendar(&account, &home, &design_col)
            .await
            .unwrap();
        assert_eq!(created.slug, design_id);
        assert_eq!(created.display_name, "Design Ops");

        // Duplicate MKCALENDAR fails cleanly with HTTP 405
        assert!(matches!(
            client.mkcalendar(&account, &home, &design_col).await,
            Err(CalDavError::Http { status: 405, .. })
        ));

        // 2. PROPFIND lists the newly created collection with color & description
        let listed = client.list_collections(&account, &home).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].display_name, "Design Ops");
        assert_eq!(listed[0].color, Some(PaletteRole::Purple.reference()));
        assert_eq!(
            listed[0].description,
            "Visual language critiques & icon reviews"
        );

        // 3. Two-way sync pushes a local event into the newly created MKCALENDAR collection
        let mut store = CalendarStore::new(vec![design_col], Vec::new());
        let now = Utc.with_ymd_and_hms(2026, 12, 13, 9, 0, 0).unwrap();
        let mut draft = EventDraft::new(
            design_id,
            EventTiming::zoned(
                shanghai(),
                NaiveDateTime::new(dec(18), NaiveTime::from_hms_opt(15, 0, 0).unwrap()),
                NaiveDateTime::new(dec(18), NaiveTime::from_hms_opt(16, 0, 0).unwrap()),
            ),
        );
        draft.summary = "Icon Grid Signoff".to_owned();
        store
            .create(
                draft,
                EventUid::from_str("icon-signoff@gds.dev").unwrap(),
                now,
            )
            .unwrap();

        let mut state = CalDavSyncState::default();
        let engine = CalDavSyncEngine::new(client.clone());
        let report = engine
            .sync_collection(&account, &listed[0], &mut store, None, &mut state)
            .await
            .unwrap();
        assert_eq!(report.pushed, 1);
        assert!(report.conflicts.is_empty());

        let _ = shutdown_tx.send(());
    };

    let (server_res, ()) = tokio::join!(server.serve(shutdown_rx), client_flow);
    server_res.unwrap();
}

#[tokio::test]
async fn conflict_resolution_supports_keep_local_force_push_and_accept_remote() {
    let work_id = CalendarId::from_str("work").unwrap();
    let work_col = CalendarCollection::local(
        work_id.clone(),
        "Work",
        CalendarColor::from(PaletteRole::Blue),
    );
    let ev_a = sample_event(&work_id, "conflict-a@gds.dev", "Design Spec A", 14, 10);
    let ev_b = sample_event(&work_id, "conflict-b@gds.dev", "Design Spec B", 15, 14);

    let server = LoopbackCalDavServer::bind(vec![work_col], vec![ev_a, ev_b])
        .await
        .unwrap();
    let handle = server.handle();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();

    let client_flow = async {
        let account = CalDavAccount {
            base_url: handle.base_url(),
            credentials: None,
        };
        let client = CalDavClient::new();
        let home = client
            .discover_calendar_home_from_well_known(&account)
            .await
            .unwrap();
        let remote = client
            .list_collections(&account, &home)
            .await
            .unwrap()
            .into_iter()
            .next()
            .unwrap();

        let temp = tempfile::tempdir().unwrap();
        let mut vdir = VdirRepository::new(temp.path().join("vdir"));
        let mut store = CalendarStore::default();
        let mut state = CalDavSyncState::default();
        let engine = CalDavSyncEngine::new(client.clone());

        // Initial pull
        let r0 = engine
            .sync_collection(&account, &remote, &mut store, Some(&mut vdir), &mut state)
            .await
            .unwrap();
        assert_eq!(r0.pulled, 2);

        let now = Utc.with_ymd_and_hms(2026, 12, 13, 8, 0, 0).unwrap();
        let uid_a = EventUid::from_str("conflict-a@gds.dev").unwrap();
        let uid_b = EventUid::from_str("conflict-b@gds.dev").unwrap();

        // Edit both A and B locally AND inject conflicting remote edits on both!
        let mut edit_a = EventDraft::from_event(&store.find(&uid_a, None).unwrap());
        edit_a.summary = "Design Spec A (Local Winner)".to_owned();
        store.edit(&uid_a, edit_a, EditScope::Series, now).unwrap();

        let mut edit_b = EventDraft::from_event(&store.find(&uid_b, None).unwrap());
        edit_b.summary = "Design Spec B (Local Discarded)".to_owned();
        store.edit(&uid_b, edit_b, EditScope::Series, now).unwrap();

        assert!(
            handle
                .inject_conflict("work", &uid_a, " (Remote Overwritten)")
                .is_some()
        );
        assert!(
            handle
                .inject_conflict("work", &uid_b, " (Remote Winner)")
                .is_some()
        );

        let r1 = engine
            .sync_collection(&account, &remote, &mut store, Some(&mut vdir), &mut state)
            .await
            .unwrap();
        assert_eq!(r1.conflicts.len(), 2);

        let conflict_a = r1.conflicts.iter().find(|c| c.uid == uid_a).unwrap();
        let conflict_b = r1.conflicts.iter().find(|c| c.uid == uid_b).unwrap();

        // 1. KeepLocalForcePush on A -> remote server adopts "Design Spec A (Local Winner)"!
        engine
            .resolve_conflict(
                &account,
                conflict_a,
                ConflictResolution::KeepLocalForcePush,
                &mut store,
                Some(&mut vdir),
                &mut state,
            )
            .await
            .unwrap();

        // 2. AcceptRemote on B -> local store & vdir adopt "Design Spec B (Remote Winner)"!
        let accept_changes = engine
            .resolve_conflict(
                &account,
                conflict_b,
                ConflictResolution::AcceptRemote,
                &mut store,
                Some(&mut vdir),
                &mut state,
            )
            .await
            .unwrap();
        assert!(!accept_changes.is_empty());
        assert_eq!(
            store.find(&uid_b, None).unwrap().summary,
            "Design Spec B (Remote Winner)"
        );

        // Verify next sync pass is 100% clean (0 conflicts, 0 pulls, 0 pushes) and remote has A's local winner!
        let r2 = engine
            .sync_collection(&account, &remote, &mut store, Some(&mut vdir), &mut state)
            .await
            .unwrap();
        assert!(r2.conflicts.is_empty());
        assert_eq!(r2.pulled, 0);
        assert_eq!(r2.pushed, 0);

        let col_url = format!("{}{}", handle.base_url(), remote.href);
        let all_remote = client
            .query_calendar(&account, &col_url, None)
            .await
            .unwrap();
        assert!(
            all_remote
                .iter()
                .any(|item| item.ics_raw.contains("Design Spec A (Local Winner)"))
        );

        let _ = shutdown_tx.send(());
    };

    let (server_res, ()) = tokio::join!(server.serve(shutdown_rx), client_flow);
    server_res.unwrap();
}

#[test]
fn url_normalization_supports_https_and_webcals() {
    use super::http::parse_http_url;

    let http_feed = parse_http_url("webcal://example.org/cal.ics").unwrap();
    assert_eq!(http_feed.as_str(), "http://example.org/cal.ics");

    let https_feed = parse_http_url("webcals://example.org/cal.ics").unwrap();
    assert_eq!(https_feed.as_str(), "https://example.org/cal.ics");

    let direct_https = parse_http_url("https://cloud.example.org/dav/").unwrap();
    assert_eq!(direct_https.scheme(), "https");

    assert!(matches!(
        parse_http_url("ftp://example.org/cal.ics"),
        Err(CalDavError::Url(_))
    ));
}

#[tokio::test]
async fn https_tls_caldav_webcals_and_vtodo_two_way_sync() {
    use super::super::todos::{TodoItem, TodoRepository, TodoStatus};
    use rcgen::{CertificateParams, KeyPair};
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use std::sync::Arc;
    use tokio_rustls::TlsAcceptor;

    let _ = rustls::crypto::ring::default_provider().install_default();
    let key = KeyPair::generate().unwrap();
    let params =
        CertificateParams::new(vec!["127.0.0.1".to_owned(), "localhost".to_owned()]).unwrap();
    let cert = params.self_signed(&key).unwrap();
    let cert_der = cert.der().clone();
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    let server_cfg = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der.clone()], key_der)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(server_cfg));

    let work_id = CalendarId::from_str("work").unwrap();
    let work_col = CalendarCollection::local(
        work_id.clone(),
        "Work TLS",
        CalendarColor::from(PaletteRole::Blue),
    );
    let server = LoopbackCalDavServer::bind(vec![work_col], Vec::new())
        .await
        .unwrap();
    let handle = server.handle();
    let https_base = format!("https://{}", handle.addr());
    let webcals_url = format!("webcals://{}/feeds/releases.ics", handle.addr());

    let seeded_uid = EventUid::from_str("remote-todo-1@gds.dev").unwrap();
    let mut seeded_todo = TodoItem::new(seeded_uid.clone(), work_id.clone(), "Ship TLS transport");
    seeded_todo.priority = 1;
    let now = Utc.with_ymd_and_hms(2026, 12, 21, 10, 0, 0).unwrap();
    seeded_todo.last_modified = Some(now);
    assert!(handle.mutate_remote_todo("work", &seeded_todo).is_some());

    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let client_flow = async {
        let account = CalDavAccount {
            base_url: https_base.clone(),
            credentials: Some(CalDavCredentials {
                username: "atlas".to_owned(),
                password: "tls-password".to_owned(),
            }),
        };

        // Untrusted self-signed cert must be rejected by default client config.
        let untrusted = CalDavClient::new();
        assert!(matches!(
            untrusted
                .discover_calendar_home_from_well_known(&account)
                .await,
            Err(CalDavError::Tls(_))
        ));

        // Trusted client accepts our custom root certificate over real TLS.
        let tls_cfg = build_tls_client_config(&[cert_der]).unwrap();
        let client = CalDavClient::with_tls_config(tls_cfg);

        let home_url = client
            .discover_calendar_home_from_well_known(&account)
            .await
            .unwrap();
        assert!(home_url.starts_with("https://"));
        assert!(home_url.ends_with("/dav/calendars/atlas/"));

        let collections = client.list_collections(&account, &home_url).await.unwrap();
        assert_eq!(collections.len(), 1);
        let remote_work = &collections[0];
        assert!(remote_work.supports_vtodo());

        let col_url = format!("{https_base}{}", remote_work.href);
        let remote_todos = client.query_todos(&account, &col_url).await.unwrap();
        assert_eq!(remote_todos.len(), 1);
        assert!(remote_todos[0].ics_raw.contains("Ship TLS transport"));

        // webcals:// feed fetch over real TLS.
        let releases_cal = CalendarId::from_str("releases").unwrap();
        let feed = client
            .fetch_webcal_feed(&webcals_url, &releases_cal)
            .await
            .unwrap();
        assert_eq!(feed.name.as_deref(), Some("GDS Release Milestones"));
        assert_eq!(feed.events.len(), 2);

        let temp = tempfile::tempdir().unwrap();
        let mut vdir = VdirRepository::new(temp.path().join("vdir"));
        let mut store = CalendarStore::default();
        let mut todos = Vec::new();
        let mut state = CalDavSyncState::default();
        let engine = CalDavSyncEngine::new(client.clone());

        // (a) Pull seeded remote VTODO into local Vec<TodoItem> and vdir.
        let r1 = engine
            .sync_collection_with_todos(
                &account,
                remote_work,
                &mut store,
                Some(&mut vdir),
                Some(&mut todos),
                &mut state,
            )
            .await
            .unwrap();
        assert_eq!(r1.todos_pulled, 1);
        assert_eq!(r1.todos_pushed, 0);
        assert_eq!(todos.len(), 1);
        assert_eq!(todos[0].summary, "Ship TLS transport");
        let on_disk = TodoRepository::load_from_vdir(vdir.root()).unwrap();
        assert_eq!(on_disk.len(), 1);
        assert_eq!(on_disk[0].uid, seeded_uid);

        // (b) Push newly created local VTODO via HTTPS PUT.
        let local_uid = EventUid::from_str("local-todo-2@gds.dev").unwrap();
        let mut local_todo = TodoItem::new(local_uid.clone(), work_id.clone(), "Verify keyring");
        local_todo.priority = 2;
        local_todo.last_modified = Some(now);
        TodoRepository::save_to_vdir(vdir.root(), &local_todo).unwrap();
        todos.push(local_todo);

        let r2 = engine
            .sync_collection_with_todos(
                &account,
                remote_work,
                &mut store,
                Some(&mut vdir),
                Some(&mut todos),
                &mut state,
            )
            .await
            .unwrap();
        assert_eq!(r2.todos_pushed, 1);
        assert_eq!(r2.todos_pulled, 0);
        assert!(r2.conflicts.is_empty());

        // (c) Pull remote VTODO status update.
        let mut remote_done = seeded_todo.clone();
        remote_done.set_completed(true, now + chrono::Duration::minutes(5));
        assert!(handle.mutate_remote_todo("work", &remote_done).is_some());

        let r3 = engine
            .sync_collection_with_todos(
                &account,
                remote_work,
                &mut store,
                Some(&mut vdir),
                Some(&mut todos),
                &mut state,
            )
            .await
            .unwrap();
        assert_eq!(r3.todos_pulled, 1);
        assert_eq!(
            todos.iter().find(|t| t.uid == seeded_uid).unwrap().status,
            TodoStatus::Completed
        );

        // (d) Concurrent local + remote VTODO edit -> conflict detected, local item preserved.
        let local_item = todos.iter_mut().find(|t| t.uid == seeded_uid).unwrap();
        local_item.summary = "Local conflicting todo".to_owned();
        local_item.last_modified = Some(now + chrono::Duration::minutes(10));

        let mut remote_conflict = remote_done.clone();
        remote_conflict.summary = "Remote conflicting todo".to_owned();
        remote_conflict.last_modified = Some(now + chrono::Duration::minutes(11));
        assert!(
            handle
                .mutate_remote_todo("work", &remote_conflict)
                .is_some()
        );

        let r4 = engine
            .sync_collection_with_todos(
                &account,
                remote_work,
                &mut store,
                Some(&mut vdir),
                Some(&mut todos),
                &mut state,
            )
            .await
            .unwrap();
        assert_eq!(r4.conflicts.len(), 1);
        assert_eq!(r4.conflicts[0].uid, seeded_uid);
        assert_eq!(
            todos.iter().find(|t| t.uid == seeded_uid).unwrap().summary,
            "Local conflicting todo"
        );

        // (e) Remote VTODO delete on a clean synced item + local VTODO delete reconcile cleanly.
        let clean_uid = EventUid::from_str("remote-todo-clean-del@gds.dev").unwrap();
        let mut clean_todo = TodoItem::new(clean_uid.clone(), work_id, "Temporary task");
        clean_todo.last_modified = Some(now);
        assert!(handle.mutate_remote_todo("work", &clean_todo).is_some());
        let r5_pull = engine
            .sync_collection_with_todos(
                &account,
                remote_work,
                &mut store,
                Some(&mut vdir),
                Some(&mut todos),
                &mut state,
            )
            .await
            .unwrap();
        assert_eq!(r5_pull.todos_pulled, 1);

        assert!(handle.delete_remote_todo("work", &clean_uid));
        todos.retain(|t| t.uid != local_uid);
        TodoRepository::delete_from_vdir(vdir.root(), &remote_work.slug, &local_uid).unwrap();

        let r5 = engine
            .sync_collection_with_todos(
                &account,
                remote_work,
                &mut store,
                Some(&mut vdir),
                Some(&mut todos),
                &mut state,
            )
            .await
            .unwrap();
        assert_eq!(r5.todos_deleted_local, 1);
        assert_eq!(r5.todos_deleted_remote, 1);
        assert!(!todos.iter().any(|t| t.uid == clean_uid));
        assert!(
            TodoRepository::load_from_vdir(vdir.root())
                .unwrap()
                .iter()
                .all(|t| t.uid != clean_uid)
        );

        let _ = shutdown_tx.send(());
    };

    let (server_res, ()) = tokio::join!(server.serve_tls(acceptor, shutdown_rx), client_flow);
    server_res.unwrap();
}
