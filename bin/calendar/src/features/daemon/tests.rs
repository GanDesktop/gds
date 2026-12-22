use super::*;
use crate::entities::{
    AlarmTrigger, CalendarCollection, CalendarColor, CalendarEvent, CalendarId, EventTiming,
    EventUid, IcsDocument, PaletteRole, PersistedReminderState,
};
use chrono::NaiveDate;
use std::str::FromStr;
use std::sync::atomic::{AtomicI64, Ordering};

fn persist_event(vdir_root: &Path, event: CalendarEvent) {
    let mut repo = VdirRepository::new(vdir_root.to_path_buf());
    let col_id = event.calendar_id.clone();
    let col = CalendarCollection::local(
        col_id.clone(),
        "Work",
        CalendarColor::from(PaletteRole::Blue),
    );
    repo.save_collection(&col).unwrap();
    let mut store = repo.load().unwrap().store;
    if store.collection(&col_id).is_none() {
        store.upsert_collection(col);
    }
    let changes = store
        .import(IcsDocument::new(None, vec![event]), &col_id)
        .unwrap();
    repo.persist(&store, &changes).unwrap();
}

fn zoned_event(uid: &str, summary: &str, start: DateTime<Utc>, alarm_min: i64) -> CalendarEvent {
    let end = start + ChronoDuration::minutes(30);
    let mut ev = CalendarEvent::new(
        EventUid::from_str(uid).unwrap(),
        CalendarId::slugify("work"),
        summary,
        EventTiming::Zoned {
            start: start.fixed_offset(),
            end: end.fixed_offset(),
            tzid: "UTC".to_owned(),
        },
    );
    ev.alarms.push(AlarmTrigger::before_start(alarm_min));
    ev.location = "Room 42".to_owned();
    ev.conference_url = Some("https://meet.gds.dev/standup".to_owned());
    ev
}

#[tokio::test]
async fn reminder_actor_fires_persists_snoozes_and_catches_up_after_suspend() {
    let temp = tempfile::tempdir().unwrap();
    let vdir_root = temp.path().join("vdir");
    let state_path = temp.path().join("state/reminders.json");

    let event_start = NaiveDate::from_ymd_opt(2026, 12, 21)
        .unwrap()
        .and_hms_opt(10, 0, 0)
        .unwrap()
        .and_utc();
    let first_event = zoned_event("standup@gds", "Daily Standup", event_start, 15);
    let first_key = ReminderKey {
        uid: first_event.uid.clone(),
        occurrence: first_event.timing.key(),
        alarm_index: 0,
    };
    persist_event(&vdir_root, first_event);

    // Start clock at T-10m (5m after the 15m VALARM deadline).
    let clock_secs = Arc::new(AtomicI64::new(
        (event_start - ChronoDuration::minutes(10)).timestamp(),
    ));
    let clock_for_actor = Arc::clone(&clock_secs);
    let clock: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync> = Arc::new(move || {
        DateTime::from_timestamp(clock_for_actor.load(Ordering::SeqCst), 0).unwrap()
    });

    let recorded = Arc::new(Mutex::new(Vec::new()));
    let summaries = Arc::new(Mutex::new(Vec::new()));
    let summaries_cb = Arc::clone(&summaries);
    let (ack_tx, mut ack_rx) = mpsc::unbounded_channel::<()>();

    let (cmd_tx, cmd_rx) = mpsc::channel(16);
    let cfg = ReminderActorConfig {
        vdir_root: vdir_root.clone(),
        reminder_state_path: state_path.clone(),
        display_tz: chrono_tz::UTC,
        periodic_tick_secs: None,
    };
    let actor = run_reminder_actor(
        cfg,
        cmd_rx,
        ReminderNotifier::Recorder(Arc::clone(&recorded)),
        clock,
        Some(Arc::new(move |s| {
            summaries_cb.lock().unwrap().push(s);
            let _ = ack_tx.send(());
        })),
    );

    let driver = async {
        // Wait for initial startup summary emission.
        ack_rx.recv().await.unwrap();

        // 1. First tick fires actionable notification with open/snooze/dismiss/join.
        cmd_tx.send(DaemonCommand::Tick).await.unwrap();
        ack_rx.recv().await.unwrap();

        // 2. Second tick at same instant must not duplicate notification.
        cmd_tx.send(DaemonCommand::Tick).await.unwrap();
        ack_rx.recv().await.unwrap();

        // 3. Snooze for 10 minutes, sync via ReloadDisk ack, advance clock +10m, tick -> fires 2nd notification.
        cmd_tx
            .send(DaemonCommand::Snooze {
                key: first_key.clone(),
                minutes: 10,
            })
            .await
            .unwrap();
        cmd_tx.send(DaemonCommand::ReloadDisk).await.unwrap();
        ack_rx.recv().await.unwrap();
        clock_secs.fetch_add(10 * 60, Ordering::SeqCst);
        cmd_tx.send(DaemonCommand::Tick).await.unwrap();
        ack_rx.recv().await.unwrap();

        // 4. Add event whose alarm elapsed 2 hours ago relative to resumed clock (+3h).
        let resumed_now =
            DateTime::from_timestamp(clock_secs.load(Ordering::SeqCst) + 3 * 3600, 0).unwrap();
        let missed_start = resumed_now - ChronoDuration::minutes(105); // alarm at resumed - 120m
        let missed_event = zoned_event("missed@gds", "Missed Review", missed_start, 15);
        persist_event(&vdir_root, missed_event);
        clock_secs.store(resumed_now.timestamp(), Ordering::SeqCst);
        cmd_tx.send(DaemonCommand::ResumedFromSleep).await.unwrap();
        ack_rx.recv().await.unwrap();

        // 5. Shutdown cleanly.
        cmd_tx.send(DaemonCommand::Shutdown).await.unwrap();
    };

    tokio::join!(actor, driver);

    let notes = recorded.lock().unwrap().clone();
    assert_eq!(
        notes.len(),
        3,
        "expected initial + snooze + catch-up notifications"
    );
    assert_eq!(notes[0].title, "Daily Standup");
    assert_eq!(notes[0].default_action.as_deref(), Some("open"));
    assert!(notes[0].default_action_target.is_some());
    let actions: Vec<&str> = notes[0].buttons.iter().map(|b| b.action.as_str()).collect();
    assert_eq!(actions, vec!["snooze", "dismiss", "join"]);
    assert_eq!(notes[1].title, "Daily Standup");
    assert_eq!(notes[2].title, "Missed Review");

    let persisted = ReminderStateStore::load(&state_path).unwrap();
    assert!(
        persisted
            .entries
            .iter()
            .any(|e| { e.uid == "standup@gds" && e.state == PersistedReminderState::Notified })
    );
    assert!(
        persisted
            .entries
            .iter()
            .any(|e| { e.uid == "missed@gds" && e.state == PersistedReminderState::Notified })
    );
    assert!(!summaries.lock().unwrap().is_empty());
}

#[test]
fn xdg_autostart_desktop_write_and_remove_roundtrip() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("autostart");
    assert!(!autostart::is_xdg_autostart_enabled(&dir));

    let path = autostart::write_xdg_autostart_desktop(&dir, true).unwrap();
    assert!(path.is_file());
    assert!(autostart::is_xdg_autostart_enabled(&dir));
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("Exec=gds-calendar --daemon"));
    assert!(text.contains("Name=GDS Calendar Daemon"));

    autostart::write_xdg_autostart_desktop(&dir, false).unwrap();
    assert!(!path.exists());
    assert!(!autostart::is_xdg_autostart_enabled(&dir));
    // Removing again when absent must remain Ok.
    autostart::write_xdg_autostart_desktop(&dir, false).unwrap();
}
