//! Deterministic unit tests for Unix-domain socket JSON-RPC 2.0 IPC and data-method dispatch.

use std::os::unix::fs::PermissionsExt as _;

use chrono::{Duration, TimeZone as _, Utc};
use chrono_tz::Tz;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixStream;
use tokio::sync::oneshot;

use super::super::{
    AlarmTrigger, CalendarCollection, CalendarColor, CalendarId, CalendarStore, EventDraft,
    EventTiming, EventUid, PaletteRole, VdirRepository,
};
use super::{
    DataRpcContext, ERR_INVALID_PARAMS, ERR_INVALID_REQUEST, ERR_METHOD_NOT_FOUND, ERR_PARSE,
    IpcError, IpcServer, JSONRPC_VERSION, RpcResponse, handle_data_rpc, ipc_call,
};

async fn send_raw_line(socket_path: &std::path::Path, line: &str) -> Value {
    let stream = UnixStream::connect(socket_path).await.unwrap();
    let (read_half, mut write_half) = stream.into_split();
    write_half
        .write_all(format!("{line}\n").as_bytes())
        .await
        .unwrap();
    write_half.flush().await.unwrap();
    let mut reader = BufReader::new(read_half);
    let mut response = String::new();
    reader.read_line(&mut response).await.unwrap();
    serde_json::from_str(&response).unwrap()
}

#[tokio::test]
async fn unix_socket_jsonrpc_roundtrip_all_methods_permissions_stale_cleanup_and_errors() {
    let temp = tempfile::tempdir().unwrap();
    let socket_path = temp.path().join("run/gds-calendar.sock");
    let vdir_root = temp.path().join("vdir");
    let accounts_path = temp.path().join("accounts.toml");
    let reminder_state_path = temp.path().join("reminders.json");

    // Pre-create a stale non-listening file at socket_path and verify bind removes it cleanly.
    std::fs::create_dir_all(socket_path.parent().unwrap()).unwrap();
    std::fs::write(&socket_path, b"stale").unwrap();

    // Seed one calendar collection and one event with a VALARM due soon.
    let mut repo = VdirRepository::new(&vdir_root);
    let cal_id = CalendarId::slugify("work");
    let collection = CalendarCollection::local(
        cal_id.clone(),
        "Work",
        CalendarColor::from(PaletteRole::Blue),
    );
    repo.save_collection(&collection).unwrap();
    let mut store = CalendarStore::new(vec![collection], Vec::new());

    let tz = Tz::UTC;
    let now = Utc.with_ymd_and_hms(2026, 12, 21, 10, 0, 0).unwrap();
    let start = now.naive_utc() + Duration::minutes(10);
    let end = start + Duration::minutes(45);
    let mut draft = EventDraft::new(cal_id, EventTiming::zoned(tz, start, end));
    draft.summary = "Standup Sync".to_owned();
    draft.location = "Room 4".to_owned();
    draft.alarms.push(AlarmTrigger::before_start(15));
    let changes = store.create(draft, EventUid::generate(), now).unwrap();
    repo.persist(&store, &changes).unwrap();

    let mut registry = super::super::AccountsRegistry::default();
    let acct = super::super::AccountRecord::new_webcal(
        "Holidays",
        "https://example.org/holidays.ics",
        1440,
    )
    .unwrap();
    registry.upsert(acct);
    registry.save(&accounts_path).unwrap();

    let (server, mut rx) = IpcServer::bind(socket_path.clone()).await.unwrap();
    let mode = std::fs::metadata(&socket_path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);

    // Binding a second server against the live socket must fail with AlreadyRunning.
    match IpcServer::bind(socket_path.clone()).await {
        Err(IpcError::AlreadyRunning(path)) => assert_eq!(path, socket_path),
        Err(other) => panic!("expected AlreadyRunning, got {other:?}"),
        Ok(_) => panic!("expected AlreadyRunning, got Ok"),
    }

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let server_task = tokio::spawn(server.serve(shutdown_rx));

    let vdir_for_srv = vdir_root.clone();
    let accounts_for_srv = accounts_path.clone();
    let rem_for_srv = reminder_state_path.clone();
    let handler_task = tokio::spawn(async move {
        let mut visible = true;
        while let Some(call) = rx.recv().await {
            let ctx = DataRpcContext {
                vdir_root: &vdir_for_srv,
                accounts_path: Some(&accounts_for_srv),
                reminder_state_path: &rem_for_srv,
                display_tz: tz,
                now,
            };
            let response = if let Some(resp) = handle_data_rpc(&call.request, &ctx) {
                resp
            } else {
                match call.request.method.as_str() {
                    "window.toggle" => {
                        visible = !visible;
                        RpcResponse::ok(call.request.id, json!({ "visible": visible }))
                    }
                    "window.show" => {
                        visible = true;
                        RpcResponse::ok(call.request.id, json!({ "ok": true }))
                    }
                    "window.hide" => {
                        visible = false;
                        RpcResponse::ok(call.request.id, json!({ "ok": true }))
                    }
                    "view.set" => {
                        let view = call.request.params.get("view").and_then(Value::as_str);
                        if let Some(v) = view {
                            RpcResponse::ok(call.request.id, json!({ "ok": true, "view": v }))
                        } else {
                            RpcResponse::err(call.request.id, ERR_INVALID_PARAMS, "missing view")
                        }
                    }
                    "date.set" => {
                        let date = call.request.params.get("date").and_then(Value::as_str);
                        if let Some(d) = date {
                            RpcResponse::ok(call.request.id, json!({ "ok": true, "date": d }))
                        } else {
                            RpcResponse::err(call.request.id, ERR_INVALID_PARAMS, "missing date")
                        }
                    }
                    "sync.now" => RpcResponse::ok(
                        call.request.id,
                        json!({ "ok": true, "message": "sync scheduled" }),
                    ),
                    other => RpcResponse::err(
                        call.request.id,
                        ERR_METHOD_NOT_FOUND,
                        format!("unknown method {other}"),
                    ),
                }
            };
            let _ = call.reply.send(response);
        }
    });

    // Exercise all 12 JSON-RPC methods.
    let toggle_res = ipc_call(&socket_path, "window.toggle", json!({}))
        .await
        .unwrap();
    assert_eq!(toggle_res["visible"], false);

    let show_res = ipc_call(
        &socket_path,
        "window.show",
        json!({ "activation_token": "tok" }),
    )
    .await
    .unwrap();
    assert_eq!(show_res["ok"], true);

    let hide_res = ipc_call(&socket_path, "window.hide", json!({}))
        .await
        .unwrap();
    assert_eq!(hide_res["ok"], true);

    let view_res = ipc_call(&socket_path, "view.set", json!({ "view": "month" }))
        .await
        .unwrap();
    assert_eq!(view_res["view"], "month");

    let date_res = ipc_call(&socket_path, "date.set", json!({ "date": "2026-12-25" }))
        .await
        .unwrap();
    assert_eq!(date_res["date"], "2026-12-25");

    let list_before = ipc_call(
        &socket_path,
        "events.list",
        json!({ "from": "2026-12-21", "to": "2026-12-22" }),
    )
    .await
    .unwrap();
    assert_eq!(list_before["events"].as_array().unwrap().len(), 1);
    assert_eq!(list_before["events"][0]["summary"], "Standup Sync");

    let next_res = ipc_call(&socket_path, "events.next", json!({ "limit": 5 }))
        .await
        .unwrap();
    assert_eq!(next_res["events"].as_array().unwrap().len(), 1);

    let qa_res = ipc_call(
        &socket_path,
        "events.quick_add",
        json!({ "text": "Design Review 2026-12-21 15:00-16:00 @Studio", "calendar": "work" }),
    )
    .await
    .unwrap();
    assert_eq!(qa_res["summary"], "Design Review");
    assert_eq!(qa_res["calendar_id"], "work");
    let created_uid = qa_res["uid"].as_str().unwrap().to_owned();

    // Verify quick_add wrote an .ics file to vdir and appears in events.list.
    let work_ics_count = std::fs::read_dir(vdir_root.join("work"))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("ics"))
        .count();
    assert_eq!(work_ics_count, 2);

    let list_after = ipc_call(
        &socket_path,
        "events.list",
        json!({ "from": "2026-12-21", "to": "2026-12-22" }),
    )
    .await
    .unwrap();
    let summaries: Vec<&str> = list_after["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["summary"].as_str())
        .collect();
    assert!(summaries.contains(&"Design Review"));
    assert!(
        list_after["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["uid"].as_str() == Some(created_uid.as_str()))
    );

    let rem_res = ipc_call(&socket_path, "reminders.list", json!({}))
        .await
        .unwrap();
    assert_eq!(rem_res["due"].as_array().unwrap().len(), 1);
    assert_eq!(rem_res["due"][0]["summary"], "Standup Sync");

    let sync_res = ipc_call(&socket_path, "sync.now", json!({})).await.unwrap();
    assert_eq!(sync_res["ok"], true);

    let acct_res = ipc_call(&socket_path, "accounts.list", json!({}))
        .await
        .unwrap();
    assert_eq!(acct_res["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(acct_res["accounts"][0]["display_name"], "Holidays");

    let status_res = ipc_call(&socket_path, "status.get", json!({}))
        .await
        .unwrap();
    assert_eq!(status_res["class"], "imminent");
    assert!(
        status_res["text"]
            .as_str()
            .unwrap()
            .contains("Standup Sync")
    );

    // Raw error paths.
    let parse_err = send_raw_line(&socket_path, "{not-json").await;
    assert_eq!(parse_err["jsonrpc"], JSONRPC_VERSION);
    assert_eq!(parse_err["error"]["code"], ERR_PARSE);

    let ver_err = send_raw_line(
        &socket_path,
        r#"{"jsonrpc":"1.0","id":7,"method":"status.get","params":{}}"#,
    )
    .await;
    assert_eq!(ver_err["id"], 7);
    assert_eq!(ver_err["error"]["code"], ERR_INVALID_REQUEST);

    let method_err = ipc_call(&socket_path, "no.such.method", json!({}))
        .await
        .unwrap_err();
    match method_err {
        IpcError::Remote(err) => assert_eq!(err.code, ERR_METHOD_NOT_FOUND),
        other => panic!("expected Remote ERR_METHOD_NOT_FOUND, got {other:?}"),
    }

    let param_err = ipc_call(&socket_path, "events.list", json!({ "from": "not-a-date" }))
        .await
        .unwrap_err();
    match param_err {
        IpcError::Remote(err) => assert_eq!(err.code, ERR_INVALID_PARAMS),
        other => panic!("expected Remote ERR_INVALID_PARAMS, got {other:?}"),
    }

    let _ = shutdown_tx.send(());
    server_task.await.unwrap();
    handler_task.await.unwrap();
    assert!(!socket_path.exists());
}
