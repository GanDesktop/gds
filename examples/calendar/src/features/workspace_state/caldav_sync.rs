//! Interactive loopback CalDAV (RFC 4791/6578/6764), `webcal://` sync, and ETag conflict resolution.

#[cfg(feature = "calendar-demo-e2e")]
mod e2e;

use std::{cell::RefCell, path::PathBuf};

use gds::{app::Gds, ui::notifications};
use tokio::sync::oneshot;
use zgui::{prelude::*, reactive::on_cleanup_local};

use crate::entities::{
    CalDavAccount, CalDavClient, CalDavError, CalDavSyncEngine, CalDavSyncState,
    CalendarCollection, CalendarColor, CalendarId, CalendarStore, ConflictResolution, EditScope,
    EventDraft, EventUid, IcsDocument, LoopbackCalDavHandle, LoopbackCalDavServer, PaletteRole,
    SourceKind, SyncConflict, VdirRepository,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictDisplay {
    pub conflict: SyncConflict,
    pub local_summary: String,
    pub remote_summary: String,
}

#[derive(Clone, Debug)]
pub struct SyncOutcome {
    pub store: CalendarStore,
    pub state: CalDavSyncState,
    pub sync_token: String,
    pub synced_etags: usize,
    pub pulled: usize,
    pub pushed: usize,
    pub conflicts: Vec<ConflictDisplay>,
    pub webcal_events: usize,
}

#[derive(Clone, Copy)]
pub struct CalDavSyncService {
    handle: StoredValue<RefCell<Option<LoopbackCalDavHandle>>, LocalStorage>,
    shutdown: StoredValue<RefCell<Option<oneshot::Sender<()>>>, LocalStorage>,
    state: StoredValue<RefCell<CalDavSyncState>, LocalStorage>,
    pub running: RwSignal<bool, LocalStorage>,
    pub busy: RwSignal<bool, LocalStorage>,
    pub server_url: RwSignal<String, LocalStorage>,
    pub webcal_url: RwSignal<String, LocalStorage>,
    pub sync_token: RwSignal<String, LocalStorage>,
    pub synced_etags: RwSignal<usize, LocalStorage>,
    pub webcal_imported: RwSignal<usize, LocalStorage>,
    pub last_summary: RwSignal<String, LocalStorage>,
    pub conflicts: RwSignal<Vec<ConflictDisplay>, LocalStorage>,
    pub push_seq: RwSignal<u32, LocalStorage>,
}

impl CalDavSyncService {
    pub fn new(vdir_root: &std::path::Path) -> Self {
        let state_path = vdir_root.join(".caldav-sync-state.json");
        let initial_state = CalDavSyncState::load(&state_path).unwrap_or_default();
        let initial_etags: usize = initial_state
            .collections
            .values()
            .map(|c| c.items.len())
            .sum();
        let initial_token = initial_state
            .collections
            .get("work")
            .and_then(|c| c.sync_token.clone())
            .unwrap_or_default();

        let shutdown = StoredValue::new_local(RefCell::new(None::<oneshot::Sender<()>>));
        on_cleanup_local(move || {
            let _ = shutdown.try_with_value(|cell| {
                if let Some(tx) = cell.borrow_mut().take() {
                    let _ = tx.send(());
                }
            });
        });

        Self {
            handle: StoredValue::new_local(RefCell::new(None)),
            shutdown,
            state: StoredValue::new_local(RefCell::new(initial_state)),
            running: RwSignal::new_local(false),
            busy: RwSignal::new_local(false),
            server_url: RwSignal::new_local(String::new()),
            webcal_url: RwSignal::new_local(String::new()),
            sync_token: RwSignal::new_local(initial_token),
            synced_etags: RwSignal::new_local(initial_etags),
            webcal_imported: RwSignal::new_local(0),
            last_summary: RwSignal::new_local(String::new()),
            conflicts: RwSignal::new_local(Vec::new()),
            push_seq: RwSignal::new_local(0),
        }
    }

    /// Starts the local loopback CalDAV/webcal server (if not running) and executes a full sync.
    pub fn start_and_sync(
        self,
        cols: Vec<CalendarCollection>,
        vdir_root: PathBuf,
        store_snapshot: CalendarStore,
        on_applied: impl Fn(CalendarStore, String) + Copy + 'static,
    ) {
        if self.busy.get_untracked() {
            return;
        }
        let Some(gds) = Gds::try_current() else {
            return;
        };
        if let Some(handle) = self.handle.with_value(|h| h.borrow().clone()) {
            self.sync_with_handle(vdir_root, store_snapshot, handle, on_applied);
            return;
        }

        self.busy.set(true);
        let scope = gds.tasks().owner_scope("CalDAV Loopback Server");
        let state_snapshot = self.state.with_value(|s| s.borrow().clone());

        let server_scope = scope.clone();
        drop(gds.tasks().spawn_ui(
            "Start Loopback CalDAV & Sync",
            async move {
                let server = LoopbackCalDavServer::bind(cols, Vec::new()).await?;
                let handle = server.handle();
                let (tx, rx) = oneshot::channel();
                drop(
                    server_scope.spawn_cancellable_named("Loopback CalDAV Serve", async move {
                        let _ = server.serve(rx).await;
                    }),
                );
                let outcome = execute_sync_roundtrip(
                    handle.well_known_url(),
                    Some(handle.webcal_feed_url()),
                    vdir_root,
                    store_snapshot,
                    state_snapshot,
                )
                .await?;
                Ok::<(LoopbackCalDavHandle, oneshot::Sender<()>, SyncOutcome), CalDavError>((
                    handle, tx, outcome,
                ))
            },
            move |result| {
                self.busy.set(false);
                match result {
                    Ok(Ok((handle, tx, outcome))) => {
                        self.server_url.set(handle.well_known_url());
                        self.webcal_url.set(handle.webcal_feed_url());
                        self.running.set(true);
                        self.handle
                            .with_value(|cell| *cell.borrow_mut() = Some(handle));
                        self.shutdown
                            .with_value(|cell| *cell.borrow_mut() = Some(tx));
                        self.apply_outcome(outcome, "CalDAV + webcal sync complete", on_applied);
                    }
                    Ok(Err(err)) => {
                        self.last_summary.set(format!("Sync error: {err}"));
                        notifications::error(format!("CalDAV sync failed: {err}"));
                    }
                    Err(err) => {
                        self.last_summary.set(format!("Task error: {err}"));
                    }
                }
            },
        ));
    }

    /// Simulates a remote calendar server edit via `LoopbackCalDavHandle` and runs RFC 6578 delta sync.
    pub fn simulate_remote_push_and_sync(
        self,
        cols: Vec<CalendarCollection>,
        vdir_root: PathBuf,
        store_snapshot: CalendarStore,
        on_applied: impl Fn(CalendarStore, String) + Copy + 'static,
    ) {
        let Some(handle) = self.handle.with_value(|h| h.borrow().clone()) else {
            self.start_and_sync(cols, vdir_root, store_snapshot, on_applied);
            return;
        };
        if self.busy.get_untracked() {
            return;
        }
        let seq = self.push_seq.get_untracked() + 1;
        self.push_seq.set(seq);
        let uid = remote_demo_uid(seq);
        let ics = remote_demo_ics(&uid, seq);
        let _ = handle.mutate_remote_event("work", &uid, ics);
        self.sync_with_handle(vdir_root, store_snapshot, handle, on_applied);
    }

    /// Injects a real two-sided local+remote ETag mismatch on a `"work"` event and syncs so the
    /// interactive Conflict Resolution card pops up live.
    pub fn simulate_etag_conflict(
        self,
        cols: Vec<CalendarCollection>,
        vdir_root: PathBuf,
        store_snapshot: CalendarStore,
        now: chrono::DateTime<chrono::Utc>,
        on_applied: impl Fn(CalendarStore, String) + Copy + 'static,
    ) {
        if self.busy.get_untracked() {
            return;
        }
        let Some(gds) = Gds::try_current() else {
            return;
        };

        let existing_handle = self.handle.with_value(|h| h.borrow().clone());
        let state_snapshot = self.state.with_value(|s| s.borrow().clone());
        let scope = gds.tasks().owner_scope("CalDAV Conflict Demo");
        self.busy.set(true);

        drop(gds.tasks().spawn_ui(
            "Simulate ETag Conflict",
            async move {
                let (handle, shutdown_tx, mut store, state) = match existing_handle {
                    Some(h) => (h, None, store_snapshot, state_snapshot),
                    None => {
                        let server = LoopbackCalDavServer::bind(cols, Vec::new()).await?;
                        let handle = server.handle();
                        let (tx, rx) = oneshot::channel();
                        drop(
                            scope.spawn_cancellable_named("Loopback CalDAV Serve", async move {
                                let _ = server.serve(rx).await;
                            }),
                        );
                        let first = execute_sync_roundtrip(
                            handle.well_known_url(),
                            Some(handle.webcal_feed_url()),
                            vdir_root.clone(),
                            store_snapshot,
                            state_snapshot,
                        )
                        .await?;
                        (handle, Some(tx), first.store, first.state)
                    }
                };

                // Pick a real synced event in "work" and mutate both remote and local copies.
                let target_event = store
                    .events()
                    .iter()
                    .find(|e| e.calendar_id.as_str() == "work" && !e.is_override())
                    .map(|e| (**e).clone());
                if let Some(ev) = target_event {
                    let _ = handle.inject_conflict("work", &ev.uid, " [Remote Edit]");
                    let mut draft = EventDraft::from_event(&ev);
                    if !draft.summary.ends_with(" [Local Edit]") {
                        draft.summary.push_str(" [Local Edit]");
                    }
                    let mut repo = VdirRepository::new(vdir_root.clone());
                    if let Ok(changes) = store.edit(&ev.uid, draft, EditScope::Series, now) {
                        repo.persist(&store, &changes)
                            .map_err(|err| CalDavError::Protocol(format!("vdir persist: {err}")))?;
                    }
                }

                let outcome = execute_sync_roundtrip(
                    handle.well_known_url(),
                    Some(handle.webcal_feed_url()),
                    vdir_root,
                    store,
                    state,
                )
                .await?;
                Ok::<
                    (
                        LoopbackCalDavHandle,
                        Option<oneshot::Sender<()>>,
                        SyncOutcome,
                    ),
                    CalDavError,
                >((handle, shutdown_tx, outcome))
            },
            move |result| {
                self.busy.set(false);
                match result {
                    Ok(Ok((handle, shutdown_tx, outcome))) => {
                        if let Some(tx) = shutdown_tx {
                            self.server_url.set(handle.well_known_url());
                            self.webcal_url.set(handle.webcal_feed_url());
                            self.running.set(true);
                            self.handle
                                .with_value(|cell| *cell.borrow_mut() = Some(handle));
                            self.shutdown
                                .with_value(|cell| *cell.borrow_mut() = Some(tx));
                        }
                        self.apply_outcome(outcome, "ETag conflict detected", on_applied);
                    }
                    Ok(Err(err)) => {
                        self.last_summary.set(format!("Sync error: {err}"));
                        notifications::error(format!("CalDAV conflict demo failed: {err}"));
                    }
                    Err(err) => {
                        self.last_summary.set(format!("Task error: {err}"));
                    }
                }
            },
        ));
    }

    /// Resolves a tracked [`SyncConflict`] using either [`ConflictResolution::KeepLocalForcePush`]
    /// or [`ConflictResolution::AcceptRemote`].
    pub fn resolve_conflict(
        self,
        conflict: SyncConflict,
        resolution: ConflictResolution,
        vdir_root: PathBuf,
        mut store_snapshot: CalendarStore,
        on_applied: impl Fn(CalendarStore, String) + Copy + 'static,
    ) {
        let Some(handle) = self.handle.with_value(|h| h.borrow().clone()) else {
            return;
        };
        let Some(gds) = Gds::try_current() else {
            return;
        };
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        let state_snapshot = self.state.with_value(|s| s.borrow().clone());
        let well_known = handle.well_known_url();
        let resolved_uid = conflict.uid.clone();

        drop(gds.tasks().spawn_ui(
            "Resolve CalDAV Conflict",
            async move {
                let client = CalDavClient::new();
                let account = CalDavAccount {
                    base_url: well_known,
                    credentials: None,
                };
                let engine = CalDavSyncEngine::new(client);
                let mut repo = VdirRepository::new(vdir_root.clone());
                let mut state = state_snapshot;
                let _changes = engine
                    .resolve_conflict(
                        &account,
                        &conflict,
                        resolution,
                        &mut store_snapshot,
                        Some(&mut repo),
                        &mut state,
                    )
                    .await?;
                let _ = state.save(&vdir_root.join(".caldav-sync-state.json"));
                let synced_etags: usize = state.collections.values().map(|c| c.items.len()).sum();
                let sync_token = state
                    .collections
                    .get("work")
                    .or_else(|| state.collections.values().next())
                    .and_then(|c| c.sync_token.clone())
                    .unwrap_or_else(|| "resolved".to_owned());
                Ok::<(CalendarStore, CalDavSyncState, String, usize), CalDavError>((
                    store_snapshot,
                    state,
                    sync_token,
                    synced_etags,
                ))
            },
            move |result| {
                self.busy.set(false);
                match result {
                    Ok(Ok((store, state, sync_token, synced_etags))) => {
                        self.state.with_value(|s| *s.borrow_mut() = state);
                        self.sync_token.set(sync_token);
                        self.synced_etags.set(synced_etags);
                        self.conflicts.update(|list| {
                            list.retain(|entry| entry.conflict.uid != resolved_uid);
                        });
                        let label = match resolution {
                            ConflictResolution::KeepLocalForcePush => {
                                "Conflict resolved: kept local copy (force pushed)"
                            }
                            ConflictResolution::AcceptRemote => {
                                "Conflict resolved: accepted remote version"
                            }
                        };
                        self.last_summary.set(label.to_owned());
                        on_applied(store, label.to_owned());
                        notifications::success(label);
                    }
                    Ok(Err(err)) => {
                        notifications::error(format!("Conflict resolution failed: {err}"));
                    }
                    Err(err) => {
                        notifications::error(format!("Conflict task failed: {err}"));
                    }
                }
            },
        ));
    }

    /// Pushes a newly created local collection to the active Loopback CalDAV server via RFC 4791
    /// §5.3.1 `MKCALENDAR`.
    pub fn push_new_calendar(self, collection: CalendarCollection) {
        let Some(handle) = self.handle.with_value(|h| h.borrow().clone()) else {
            return;
        };
        let Some(gds) = Gds::try_current() else {
            return;
        };
        let well_known = handle.well_known_url();
        let display_name = collection.display_name.clone();
        drop(gds.tasks().spawn_ui(
            "CalDAV MKCALENDAR",
            async move {
                let client = CalDavClient::new();
                let account = CalDavAccount {
                    base_url: well_known,
                    credentials: None,
                };
                let home = client
                    .discover_calendar_home_from_well_known(&account)
                    .await?;
                client.mkcalendar(&account, &home, &collection).await
            },
            move |result| match result {
                Ok(Ok(remote)) => {
                    notifications::success(format!(
                        "Synced new calendar \"{display_name}\" via MKCALENDAR ({})",
                        remote.href
                    ));
                }
                Ok(Err(err)) => {
                    notifications::error(format!(
                        "MKCALENDAR failed for \"{display_name}\": {err}"
                    ));
                }
                Err(err) => {
                    notifications::error(format!("MKCALENDAR task failed: {err}"));
                }
            },
        ));
    }

    fn sync_with_handle(
        self,
        vdir_root: PathBuf,
        store_snapshot: CalendarStore,
        handle: LoopbackCalDavHandle,
        on_applied: impl Fn(CalendarStore, String) + Copy + 'static,
    ) {
        let Some(gds) = Gds::try_current() else {
            return;
        };
        self.busy.set(true);
        let state_snapshot = self.state.with_value(|s| s.borrow().clone());
        let well_known = handle.well_known_url();
        let webcal = handle.webcal_feed_url();

        drop(gds.tasks().spawn_ui(
            "Incremental CalDAV Sync",
            async move {
                execute_sync_roundtrip(
                    well_known,
                    Some(webcal),
                    vdir_root,
                    store_snapshot,
                    state_snapshot,
                )
                .await
            },
            move |result| {
                self.busy.set(false);
                match result {
                    Ok(Ok(outcome)) => {
                        self.apply_outcome(outcome, "Incremental CalDAV delta synced", on_applied);
                    }
                    Ok(Err(err)) => {
                        self.last_summary.set(format!("Sync error: {err}"));
                        notifications::error(format!("CalDAV sync failed: {err}"));
                    }
                    Err(err) => {
                        self.last_summary.set(format!("Task error: {err}"));
                    }
                }
            },
        ));
    }

    fn apply_outcome(
        self,
        outcome: SyncOutcome,
        prefix: &str,
        on_applied: impl Fn(CalendarStore, String),
    ) {
        let conflict_count = outcome.conflicts.len();
        let summary = format!(
            "{prefix}: pulled {}, pushed {}, {} ETags, {} webcal, {} conflicts",
            outcome.pulled,
            outcome.pushed,
            outcome.synced_etags,
            outcome.webcal_events,
            conflict_count
        );
        self.state.with_value(|s| *s.borrow_mut() = outcome.state);
        self.sync_token.set(outcome.sync_token);
        self.synced_etags.set(outcome.synced_etags);
        self.webcal_imported.set(outcome.webcal_events);
        self.conflicts.set(outcome.conflicts);
        self.last_summary.set(summary.clone());
        on_applied(outcome.store, summary.clone());
        if conflict_count > 0 {
            notifications::warning(summary);
        } else {
            notifications::success(summary);
        }
    }
}

async fn execute_sync_roundtrip(
    well_known_url: String,
    webcal_url: Option<String>,
    vdir_root: PathBuf,
    mut store: CalendarStore,
    mut state: CalDavSyncState,
) -> Result<SyncOutcome, CalDavError> {
    let client = CalDavClient::new();
    let account = CalDavAccount {
        base_url: well_known_url,
        credentials: None,
    };
    let home = client
        .discover_calendar_home_from_well_known(&account)
        .await?;
    let remotes = client.list_collections(&account, &home).await?;
    let engine = CalDavSyncEngine::new(client.clone());
    let mut repo = VdirRepository::new(vdir_root.clone());

    let mut pulled = 0_usize;
    let mut pushed = 0_usize;
    let mut conflicts = Vec::new();

    for remote in &remotes {
        let report = engine
            .sync_collection(&account, remote, &mut store, Some(&mut repo), &mut state)
            .await?;
        pulled += report.pulled;
        pushed += report.pushed;
        for conflict in report.conflicts {
            let local_summary = store
                .find(&conflict.uid, None)
                .map(|ev| ev.summary.clone())
                .unwrap_or_else(|| conflict.uid.as_str().to_owned());
            let col_url = url::Url::parse(&account.base_url)
                .and_then(|base| base.join(&remote.href))
                .map_or_else(|_| remote.href.clone(), |u| u.to_string());
            let remote_summary = client
                .multiget(&account, &col_url, std::slice::from_ref(&conflict.href))
                .await
                .ok()
                .and_then(|mut res| res.pop())
                .and_then(|r| IcsDocument::parse(r.ics_raw.as_bytes(), &conflict.calendar_id).ok())
                .and_then(|doc| doc.events.into_iter().next().map(|e| e.summary))
                .unwrap_or_else(|| {
                    format!(
                        "Remote ({})",
                        conflict.remote_etag.as_deref().unwrap_or("deleted")
                    )
                });
            conflicts.push(ConflictDisplay {
                conflict,
                local_summary,
                remote_summary,
            });
        }
    }

    let mut webcal_events = 0_usize;
    if let Some(url) = webcal_url {
        let feed_id = CalendarId::slugify("releases-feed");
        if store.collection(&feed_id).is_none() {
            let mut feed_col = CalendarCollection::local(
                feed_id.clone(),
                "Releases (webcal)",
                CalendarColor::from(PaletteRole::Purple),
            );
            feed_col.source = SourceKind::WebcalFeed;
            feed_col.read_only = true;
            feed_col.description = format!("Subscribed via {url}");
            repo.save_collection(&feed_col)
                .map_err(|err| CalDavError::Protocol(format!("vdir save_collection: {err}")))?;
            store.upsert_collection(feed_col);
        }
        if let Ok(doc) = client.fetch_webcal_feed(&url, &feed_id).await {
            webcal_events = doc.events.len();
            if let Some(mut col) = store.collection(&feed_id).cloned() {
                col.read_only = false;
                store.upsert_collection(col.clone());
                if let Ok(changes) = store.import(doc, &feed_id) {
                    repo.persist(&store, &changes).map_err(|err| {
                        CalDavError::Protocol(format!("vdir webcal persist: {err}"))
                    })?;
                }
                col.read_only = true;
                store.upsert_collection(col);
            }
        }
    }

    let state_path = vdir_root.join(".caldav-sync-state.json");
    let _ = state.save(&state_path);

    let synced_etags: usize = state.collections.values().map(|c| c.items.len()).sum();
    let sync_token = state
        .collections
        .get("work")
        .or_else(|| state.collections.values().next())
        .and_then(|c| c.sync_token.clone())
        .unwrap_or_else(|| "initial".to_owned());

    Ok(SyncOutcome {
        store,
        state,
        sync_token,
        synced_etags,
        pulled,
        pushed,
        conflicts,
        webcal_events,
    })
}

fn remote_demo_uid(seq: u32) -> EventUid {
    format!("caldav-remote-push-{seq}@gds.dev")
        .parse()
        .unwrap_or_else(|_| EventUid::generate())
}

fn remote_demo_ics(uid: &EventUid, seq: u32) -> String {
    let hour = 16 + (seq % 3);
    format!(
        "BEGIN:VCALENDAR\r\n\
         VERSION:2.0\r\n\
         PRODID:-//GanDesktop//CalDAV Loopback//EN\r\n\
         BEGIN:VEVENT\r\n\
         UID:{uid}\r\n\
         DTSTAMP:20261213T050000Z\r\n\
         DTSTART;TZID=Asia/Shanghai:20261213T{hour:02}0000\r\n\
         DTEND;TZID=Asia/Shanghai:20261213T{hour:02}4500\r\n\
         SUMMARY:Remote CalDAV Push #{seq}: Sync-Token Verification\r\n\
         LOCATION:Loopback RFC 6578\r\n\
         DESCRIPTION:Pushed remotely on LoopbackCalDavServer and pulled incrementally via sync-collection.\r\n\
         STATUS:CONFIRMED\r\n\
         END:VEVENT\r\n\
         END:VCALENDAR\r\n"
    )
}
