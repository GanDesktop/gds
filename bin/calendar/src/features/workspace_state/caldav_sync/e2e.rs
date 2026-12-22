//! Deterministic headless E2E helpers for loopback CalDAV sync and ETag conflict captures.

use std::path::PathBuf;

use tokio::sync::oneshot;
use zgui::prelude::*;

use super::{CalDavSyncService, execute_sync_roundtrip, remote_demo_ics, remote_demo_uid};
use crate::entities::{
    CalDavAccount, CalDavClient, CalDavError, CalDavSyncEngine, CalendarCollection, CalendarStore,
    ConflictResolution, EditScope, EventDraft, LoopbackCalDavServer, VdirRepository,
};

impl CalDavSyncService {
    /// Synchronous loopback CalDAV + remote-push roundtrip for deterministic headless E2E captures.
    pub fn run_e2e_demo_roundtrip(
        self,
        cols: Vec<CalendarCollection>,
        vdir_root: PathBuf,
        store_snapshot: CalendarStore,
        supervisor: &gds::service::task_manager::Supervisor,
        on_applied: impl Fn(CalendarStore, String),
    ) -> anyhow::Result<()> {
        let state_snapshot = self.state.with_value(|s| s.borrow().clone());
        let scope = supervisor.scope();

        let (handle, tx, outcome) =
            supervisor.block_on_named("E2E CalDAV Loopback", async move {
                let server = LoopbackCalDavServer::bind(cols, Vec::new()).await?;
                let handle = server.handle();
                let (tx, rx) = oneshot::channel();
                drop(
                    scope.spawn_cancellable_named("E2E CalDAV Serve", async move {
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
                let uid = remote_demo_uid(1);
                let _ = handle.mutate_remote_event("work", &uid, remote_demo_ics(&uid, 1));
                let second = execute_sync_roundtrip(
                    handle.well_known_url(),
                    Some(handle.webcal_feed_url()),
                    vdir_root,
                    first.store,
                    first.state,
                )
                .await?;
                Ok::<_, CalDavError>((handle, tx, second))
            })??;

        self.server_url.set(handle.well_known_url());
        self.webcal_url.set(handle.webcal_feed_url());
        self.running.set(true);
        self.push_seq.set(1);
        self.handle
            .with_value(|cell| *cell.borrow_mut() = Some(handle));
        self.shutdown
            .with_value(|cell| *cell.borrow_mut() = Some(tx));
        self.apply_outcome(outcome, "Incremental CalDAV delta synced", on_applied);
        Ok(())
    }

    /// Synchronous E2E helper injecting a real ETag conflict on the active loopback server so the
    /// Conflict Resolution card can be captured and verified.
    pub fn run_e2e_inject_conflict(
        self,
        vdir_root: PathBuf,
        mut store_snapshot: CalendarStore,
        now: chrono::DateTime<chrono::Utc>,
        supervisor: &gds::service::task_manager::Supervisor,
        on_applied: impl Fn(CalendarStore, String),
    ) -> anyhow::Result<()> {
        let handle = self
            .handle
            .with_value(|h| h.borrow().clone())
            .ok_or_else(|| anyhow::anyhow!("CalDAV loopback server must be started first"))?;
        let state_snapshot = self.state.with_value(|s| s.borrow().clone());

        let outcome = supervisor.block_on_named("E2E CalDAV Conflict", async move {
            let target_event = store_snapshot
                .events()
                .iter()
                .find(|e| e.calendar_id.as_str() == "work" && !e.is_override())
                .map(|e| (**e).clone())
                .ok_or_else(|| CalDavError::Protocol("no work event for conflict".to_owned()))?;
            let _ = handle.inject_conflict("work", &target_event.uid, " [Remote Edit]");
            let mut draft = EventDraft::from_event(&target_event);
            draft.summary.push_str(" [Local Edit]");
            let mut repo = VdirRepository::new(vdir_root.clone());
            if let Ok(changes) =
                store_snapshot.edit(&target_event.uid, draft, EditScope::Series, now)
            {
                repo.persist(&store_snapshot, &changes)
                    .map_err(|err| CalDavError::Protocol(format!("vdir persist: {err}")))?;
            }
            execute_sync_roundtrip(
                handle.well_known_url(),
                Some(handle.webcal_feed_url()),
                vdir_root,
                store_snapshot,
                state_snapshot,
            )
            .await
        })??;

        self.apply_outcome(outcome, "ETag conflict detected", on_applied);
        Ok(())
    }

    /// Synchronous E2E helper verifying conflict resolution clears the conflict cleanly.
    pub fn run_e2e_resolve_first_conflict(
        self,
        resolution: ConflictResolution,
        vdir_root: PathBuf,
        mut store_snapshot: CalendarStore,
        supervisor: &gds::service::task_manager::Supervisor,
        on_applied: impl Fn(CalendarStore, String),
    ) -> anyhow::Result<()> {
        let handle = self
            .handle
            .with_value(|h| h.borrow().clone())
            .ok_or_else(|| anyhow::anyhow!("CalDAV loopback server must be started first"))?;
        let entry = self
            .conflicts
            .get_untracked()
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("expected at least one CalDAV conflict"))?;
        let state_snapshot = self.state.with_value(|s| s.borrow().clone());
        let well_known = handle.well_known_url();
        let resolved_uid = entry.conflict.uid.clone();

        let (store, state, sync_token, synced_etags) =
            supervisor.block_on_named("E2E Resolve Conflict", async move {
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
                        &entry.conflict,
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
                Ok::<_, CalDavError>((store_snapshot, state, sync_token, synced_etags))
            })??;

        self.state.with_value(|s| *s.borrow_mut() = state);
        self.sync_token.set(sync_token);
        self.synced_etags.set(synced_etags);
        self.conflicts
            .update(|list| list.retain(|item| item.conflict.uid != resolved_uid));
        on_applied(store, "CalDAV conflict resolved".to_owned());
        Ok(())
    }
}
