//! Two-way CalDAV collection sync engine, persistent sync state, and ETag conflict resolution.
//!
//! Server hrefs and ETags are persisted in a separate JSON state file outside the `vdir` tree so
//! collections remain interoperable with `vdirsyncer` and `khal`.

mod vtodo;

use super::super::ics::IcsDocument;
use super::super::model::{
    CalendarCollection, CalendarColor, CalendarId, EditScope, EventUid, PaletteRole,
};
use super::super::store::{CalendarStore, ChangeSet, ResourceRef};
use super::super::todos::TodoItem;
use super::super::vdir::{VdirRepository, sanitize_uid_filename};
use super::http::parse_http_url;
use super::{CalDavAccount, CalDavClient, CalDavError, RemoteCollection, resolve_href, sha256_hex};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::str::FromStr;
use vtodo::{TodoSyncBatch, contains_vtodo};

/// Per-UID sync tracking entry persisted to disk across runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedItemState {
    pub href: String,
    pub etag: String,
    /// SHA-256 hex digest of the canonical serialized resource at the last clean sync.
    pub local_hash: String,
}

/// Persistent sync state for one CalDAV collection (`sync-token`, `ctag`, and ETag map).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionSyncState {
    pub collection_href: String,
    pub sync_token: Option<String>,
    pub ctag: Option<String>,
    /// Keyed by RFC 5545 `UID`.
    pub items: BTreeMap<String, SyncedItemState>,
    /// Keyed by RFC 5545 `VTODO` `UID`.
    #[serde(default)]
    pub todo_items: BTreeMap<String, SyncedItemState>,
}

/// On-disk JSON sync state shared across all CalDAV collections of an account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalDavSyncState {
    /// Keyed by collection slug (`CalendarId`).
    pub collections: BTreeMap<String, CollectionSyncState>,
}

impl CalDavSyncState {
    /// Loads persisted sync state from `path`; a missing file yields an empty state.
    ///
    /// # Errors
    ///
    /// Fails on I/O or JSON syntax errors.
    pub fn load(path: &Path) -> Result<Self, CalDavError> {
        match fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| CalDavError::StateIo {
                path: path.to_path_buf(),
                detail: e.to_string(),
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(CalDavError::StateIo {
                path: path.to_path_buf(),
                detail: e.to_string(),
            }),
        }
    }

    /// Atomically saves sync state as pretty JSON to `path`.
    ///
    /// # Errors
    ///
    /// Fails on filesystem I/O or serialization errors.
    pub fn save(&self, path: &Path) -> Result<(), CalDavError> {
        let json = serde_json::to_string_pretty(self).map_err(|e| CalDavError::StateIo {
            path: path.to_path_buf(),
            detail: e.to_string(),
        })?;
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| CalDavError::StateIo {
                path: parent.to_path_buf(),
                detail: e.to_string(),
            })?;
        }
        let mut tmp =
            tempfile::NamedTempFile::new_in(parent).map_err(|e| CalDavError::StateIo {
                path: parent.to_path_buf(),
                detail: e.to_string(),
            })?;
        tmp.write_all(json.as_bytes())
            .map_err(|e| CalDavError::StateIo {
                path: path.to_path_buf(),
                detail: e.to_string(),
            })?;
        tmp.as_file().sync_all().map_err(|e| CalDavError::StateIo {
            path: path.to_path_buf(),
            detail: e.to_string(),
        })?;
        tmp.persist(path).map_err(|e| CalDavError::StateIo {
            path: path.to_path_buf(),
            detail: e.error.to_string(),
        })?;
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    }
}

/// Concurrent local and remote edit detected during two-way reconciliation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncConflict {
    pub calendar_id: CalendarId,
    pub uid: EventUid,
    pub href: String,
    pub local_etag: String,
    pub remote_etag: Option<String>,
}

/// Strategy chosen by the user to resolve a [`SyncConflict`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictResolution {
    /// Overwrite the remote server with the local version (force `PUT` / `DELETE`).
    KeepLocalForcePush,
    /// Discard the conflicting local change and adopt the remote server's version.
    AcceptRemote,
}

/// Summary of one two-way CalDAV collection synchronization pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub pulled: usize,
    pub pushed: usize,
    pub deleted_local: usize,
    pub deleted_remote: usize,
    pub todos_pulled: usize,
    pub todos_pushed: usize,
    pub todos_deleted_local: usize,
    pub todos_deleted_remote: usize,
    pub conflicts: Vec<SyncConflict>,
    pub sync_token: Option<String>,
    pub changes: ChangeSet,
}

/// Two-way CalDAV synchronizer reconciling remote RFC 6578 deltas & ETags with [`CalendarStore`].
#[derive(Debug, Clone, Default)]
pub struct CalDavSyncEngine {
    client: CalDavClient,
}

impl CalDavSyncEngine {
    #[must_use]
    pub fn new(client: CalDavClient) -> Self {
        Self { client }
    }

    /// Runs a full two-way sync pass for `remote` against `store` (and optionally persists
    /// resulting changes atomically to `vdir`).
    ///
    /// # Errors
    ///
    /// Fails on transport/XML errors or local store/vdir persistence errors. Individual item
    /// edit conflicts are surfaced in [`SyncReport::conflicts`] without aborting the batch.
    pub async fn sync_collection(
        &self,
        account: &CalDavAccount,
        remote: &RemoteCollection,
        store: &mut CalendarStore,
        vdir: Option<&mut VdirRepository>,
        state: &mut CalDavSyncState,
    ) -> Result<SyncReport, CalDavError> {
        self.sync_collection_with_todos(account, remote, store, vdir, None, state)
            .await
    }

    /// Runs a full two-way sync pass for `VEVENT` and optional `VTODO` items in `remote`.
    ///
    /// # Errors
    ///
    /// Fails on transport/XML errors or local store/vdir persistence errors. Individual item
    /// edit conflicts are surfaced in [`SyncReport::conflicts`] without aborting the batch.
    pub async fn sync_collection_with_todos(
        &self,
        account: &CalDavAccount,
        remote: &RemoteCollection,
        store: &mut CalendarStore,
        vdir: Option<&mut VdirRepository>,
        mut todos: Option<&mut Vec<TodoItem>>,
        state: &mut CalDavSyncState,
    ) -> Result<SyncReport, CalDavError> {
        let base_url = parse_http_url(&account.base_url)?;
        let collection_url = resolve_href(&base_url, &remote.href)?;

        // Ensure local collection exists in store & vdir before reconciling events.
        if store.collection(&remote.slug).is_none() {
            let color = remote.color.map_or_else(
                || CalendarColor::from(PaletteRole::Blue),
                CalendarColor::from,
            );
            let mut col =
                CalendarCollection::local(remote.slug.clone(), &remote.display_name, color);
            col.description = remote.description.clone();
            if let Some(repo) = vdir.as_deref() {
                repo.save_collection(&col)?;
            }
            store.upsert_collection(col);
        }

        let col_state = state
            .collections
            .entry(remote.slug.as_str().to_owned())
            .or_insert_with(|| CollectionSyncState {
                collection_href: remote.href.clone(),
                ..CollectionSyncState::default()
            });
        col_state.collection_href = remote.href.clone();
        col_state.ctag = remote.ctag.clone();

        // 1. Fetch remote delta via RFC 6578 sync-collection (retrying full sync on token expiry).
        let delta = match self
            .client
            .sync_collection(account, &collection_url, col_state.sync_token.as_deref())
            .await
        {
            Ok(d) => d,
            Err(CalDavError::SyncTokenExpired) => {
                col_state.sync_token = None;
                self.client
                    .sync_collection(account, &collection_url, None)
                    .await?
            }
            Err(e) => return Err(e),
        };

        // Snapshot local resources currently in `remote.slug`.
        let local_uids: HashSet<EventUid> = store
            .events()
            .iter()
            .filter(|e| e.calendar_id == remote.slug)
            .map(|e| e.uid.clone())
            .collect();
        let mut local_hashes: HashMap<String, (EventUid, String, String)> = HashMap::new();
        for uid in &local_uids {
            if let Some(doc) = store.export_resource(uid) {
                let ics = doc.to_ics();
                let hash = canonical_event_hash(&doc);
                local_hashes.insert(uid.as_str().to_owned(), (uid.clone(), ics, hash));
            }
        }

        let href_to_uid: HashMap<String, String> = col_state
            .items
            .iter()
            .map(|(uid, item)| (item.href.clone(), uid.clone()))
            .collect();
        let todo_href_to_uid: HashMap<String, String> = col_state
            .todo_items
            .iter()
            .map(|(uid, item)| (item.href.clone(), uid.clone()))
            .collect();
        let mut todo_batch = todos
            .as_deref()
            .map(|list| TodoSyncBatch::new(list, &remote.slug, col_state));
        let vdir_root = vdir.as_deref().map(|repo| repo.root().to_path_buf());

        let mut report = SyncReport::default();
        let mut conflicted_uids: HashSet<String> = HashSet::new();
        let mut handled_remote_uids: HashSet<String> = HashSet::new();

        // 2. Pull remotely changed items whose ETag differs from last synced state.
        let mut fetch_hrefs = Vec::new();
        for item in &delta.changed {
            let unchanged_event = href_to_uid
                .get(&item.href)
                .and_then(|uid| col_state.items.get(uid))
                .is_some_and(|saved| saved.etag == item.etag);
            let unchanged_todo = todo_href_to_uid
                .get(&item.href)
                .and_then(|uid| col_state.todo_items.get(uid))
                .is_some_and(|saved| saved.etag == item.etag);
            if !unchanged_event && !unchanged_todo {
                fetch_hrefs.push(item.href.clone());
            }
        }

        let fetched = self
            .client
            .multiget(account, &collection_url, &fetch_hrefs)
            .await?;
        for res in fetched {
            if contains_vtodo(&res.ics_raw) {
                if let (Some(batch), Some(todo_list)) = (todo_batch.as_mut(), todos.as_deref_mut())
                {
                    batch.apply_remote_todo(
                        &res,
                        &remote.slug,
                        todo_list,
                        vdir_root.as_deref(),
                        col_state,
                        &mut report,
                    )?;
                }
                continue;
            }
            let doc = IcsDocument::parse(res.ics_raw.as_bytes(), &remote.slug)?;
            let Some(uid) = doc.events.first().map(|e| e.uid.clone()) else {
                continue;
            };
            let uid_key = uid.as_str().to_owned();
            handled_remote_uids.insert(uid_key.clone());

            let locally_dirty = match (col_state.items.get(&uid_key), local_hashes.get(&uid_key)) {
                (Some(prev), Some((_, _, cur_hash))) => cur_hash != &prev.local_hash,
                (None, Some(_)) => true, // Created locally AND remotely with same UID!
                _ => false,
            };

            if locally_dirty {
                let local_etag = col_state
                    .items
                    .get(&uid_key)
                    .map(|s| s.etag.clone())
                    .unwrap_or_default();
                report.conflicts.push(SyncConflict {
                    calendar_id: remote.slug.clone(),
                    uid,
                    href: res.href,
                    local_etag,
                    remote_etag: Some(res.etag),
                });
                conflicted_uids.insert(uid_key);
                continue;
            }

            let changes = store.import(doc, &remote.slug)?;
            report.changes.merge(changes);
            report.pulled += 1;

            let post_hash = store
                .export_resource(&uid)
                .map(|d| canonical_event_hash(&d))
                .unwrap_or_default();
            col_state.items.insert(
                uid_key,
                SyncedItemState {
                    href: res.href,
                    etag: res.etag,
                    local_hash: post_hash,
                },
            );
        }

        // 3. Apply remote deletions reported by RFC 6578.
        let now = Utc::now();
        for href in &delta.deleted_hrefs {
            let Some(uid_key) = href_to_uid.get(href) else {
                if let (Some(batch), Some(todo_list)) = (todo_batch.as_mut(), todos.as_deref_mut())
                {
                    let _ = batch.apply_remote_delete(
                        href,
                        &remote.slug,
                        todo_list,
                        vdir_root.as_deref(),
                        col_state,
                        &mut report,
                    )?;
                }
                continue;
            };
            handled_remote_uids.insert(uid_key.clone());
            let Ok(uid) = EventUid::from_str(uid_key) else {
                continue;
            };
            let locally_dirty = match (col_state.items.get(uid_key), local_hashes.get(uid_key)) {
                (Some(prev), Some((_, _, cur_hash))) => cur_hash != &prev.local_hash,
                _ => false,
            };
            if locally_dirty {
                let local_etag = col_state
                    .items
                    .get(uid_key)
                    .map(|s| s.etag.clone())
                    .unwrap_or_default();
                report.conflicts.push(SyncConflict {
                    calendar_id: remote.slug.clone(),
                    uid,
                    href: href.clone(),
                    local_etag,
                    remote_etag: None,
                });
                conflicted_uids.insert(uid_key.clone());
                continue;
            }
            if local_hashes.contains_key(uid_key) {
                let del = store.delete(&uid, EditScope::Series, now)?;
                report.changes.merge(del);
                report.deleted_local += 1;
            }
            col_state.items.remove(uid_key);
        }

        // 4. Push local creations and modifications not already handled or conflicted.
        let mut to_push: Vec<(String, EventUid, String, String)> = local_hashes
            .into_iter()
            .filter(|(uid_key, _)| {
                !handled_remote_uids.contains(uid_key) && !conflicted_uids.contains(uid_key)
            })
            .filter(|(uid_key, (_, _, cur_hash))| {
                col_state
                    .items
                    .get(uid_key)
                    .is_none_or(|prev| prev.local_hash != *cur_hash)
            })
            .map(|(k, (uid, ics, hash))| (k, uid, ics, hash))
            .collect();
        to_push.sort_by(|a, b| a.0.cmp(&b.0));

        for (uid_key, uid, ics, cur_hash) in to_push {
            let existing = col_state.items.get(&uid_key).cloned();
            let href = match &existing {
                Some(prev) => prev.href.clone(),
                None => format!(
                    "{}/{}.ics",
                    remote.href.trim_end_matches('/'),
                    sanitize_uid_filename(&uid)
                ),
            };
            let resource_url = resolve_href(&base_url, &href)?;
            match self
                .client
                .put_event(
                    account,
                    &resource_url,
                    &ics,
                    existing.as_ref().map(|e| e.etag.as_str()),
                )
                .await
            {
                Ok(new_etag) => {
                    col_state.items.insert(
                        uid_key,
                        SyncedItemState {
                            href,
                            etag: new_etag,
                            local_hash: cur_hash,
                        },
                    );
                    report.pushed += 1;
                }
                Err(CalDavError::Conflict { remote_etag, .. }) => {
                    report.conflicts.push(SyncConflict {
                        calendar_id: remote.slug.clone(),
                        uid,
                        href,
                        local_etag: existing.map(|e| e.etag).unwrap_or_default(),
                        remote_etag,
                    });
                }
                Err(e) => return Err(e),
            }
        }

        // 5. Push local deletions (previously synced UIDs that are no longer in `store`).
        let locally_deleted: Vec<(String, SyncedItemState)> = col_state
            .items
            .iter()
            .filter(|(uid_key, _)| {
                !handled_remote_uids.contains(*uid_key)
                    && !conflicted_uids.contains(*uid_key)
                    && !local_uids.iter().any(|u| u.as_str() == uid_key.as_str())
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        for (uid_key, prev) in locally_deleted {
            let resource_url = resolve_href(&base_url, &prev.href)?;
            match self
                .client
                .delete_event(account, &resource_url, Some(&prev.etag))
                .await
            {
                Ok(()) => {
                    col_state.items.remove(&uid_key);
                    report.deleted_remote += 1;
                }
                Err(CalDavError::Conflict { remote_etag, .. }) => {
                    if let Ok(uid) = EventUid::from_str(&uid_key) {
                        report.conflicts.push(SyncConflict {
                            calendar_id: remote.slug.clone(),
                            uid,
                            href: prev.href,
                            local_etag: prev.etag,
                            remote_etag,
                        });
                    }
                }
                Err(e) => return Err(e),
            }
        }

        // 6. Push local VTODO creations, updates, and deletions when VTODO is supported.
        if let Some(batch) = todo_batch.as_ref()
            && remote.supports_vtodo()
        {
            batch
                .push_local_changes(
                    &self.client,
                    account,
                    &base_url,
                    remote,
                    col_state,
                    &mut report,
                )
                .await?;
        }

        // Refresh sync-token when we pushed writes so the server's latest revision is captured.
        if report.pushed > 0
            || report.deleted_remote > 0
            || report.todos_pushed > 0
            || report.todos_deleted_remote > 0
        {
            if let Ok(fresh) = self
                .client
                .sync_collection(account, &collection_url, delta.sync_token.as_deref())
                .await
                && fresh.sync_token.is_some()
            {
                col_state.sync_token = fresh.sync_token;
            } else {
                col_state.sync_token = delta.sync_token;
            }
        } else {
            col_state.sync_token = delta.sync_token;
        }
        report.sync_token = col_state.sync_token.clone();

        if let Some(repo) = vdir
            && !report.changes.is_empty()
        {
            repo.persist(store, &report.changes)?;
        }

        Ok(report)
    }

    /// Resolves a single [`SyncConflict`] by either force-pushing the local state or accepting
    /// the remote server's version, updating `store`, optional `vdir`, and `state`.
    ///
    /// # Errors
    ///
    /// Fails on network, HTTP, XML, store, or vdir I/O errors.
    pub async fn resolve_conflict(
        &self,
        account: &CalDavAccount,
        conflict: &SyncConflict,
        resolution: ConflictResolution,
        store: &mut CalendarStore,
        vdir: Option<&mut VdirRepository>,
        state: &mut CalDavSyncState,
    ) -> Result<ChangeSet, CalDavError> {
        let base_url = parse_http_url(&account.base_url)?;
        let resource_url = resolve_href(&base_url, &conflict.href)?;
        let slug = conflict.calendar_id.as_str().to_owned();
        let uid_key = conflict.uid.as_str().to_owned();
        let mut changes = ChangeSet::default();

        match resolution {
            ConflictResolution::KeepLocalForcePush => {
                if let Some(doc) = store.export_resource(&conflict.uid) {
                    let ics = doc.to_ics();
                    let cur_hash = canonical_event_hash(&doc);
                    // Force overwrite using current remote ETag when present, or unconditional `*`.
                    let match_etag = conflict.remote_etag.as_deref().unwrap_or("*");
                    let new_etag = self
                        .client
                        .put_event(account, &resource_url, &ics, Some(match_etag))
                        .await?;
                    let col_state = state.collections.entry(slug).or_default();
                    col_state.items.insert(
                        uid_key,
                        SyncedItemState {
                            href: conflict.href.clone(),
                            etag: new_etag,
                            local_hash: cur_hash,
                        },
                    );
                } else {
                    // Local copy was deleted while edited remotely: force delete on server.
                    let match_etag = conflict.remote_etag.as_deref().unwrap_or("*");
                    self.client
                        .delete_event(account, &resource_url, Some(match_etag))
                        .await?;
                    if let Some(col_state) = state.collections.get_mut(&slug) {
                        col_state.items.remove(&uid_key);
                    }
                }
            }
            ConflictResolution::AcceptRemote => {
                if conflict.remote_etag.is_some() {
                    let collection_href = state
                        .collections
                        .get(&slug)
                        .map(|c| c.collection_href.clone())
                        .filter(|h| !h.is_empty())
                        .unwrap_or_else(|| {
                            conflict
                                .href
                                .rsplit_once('/')
                                .map_or("/".to_owned(), |(dir, _)| format!("{dir}/"))
                        });
                    let collection_url = resolve_href(&base_url, &collection_href)?;
                    let fetched = self
                        .client
                        .multiget(
                            account,
                            &collection_url,
                            std::slice::from_ref(&conflict.href),
                        )
                        .await?;
                    if let Some(res) = fetched.into_iter().next() {
                        let doc =
                            IcsDocument::parse(res.ics_raw.as_bytes(), &conflict.calendar_id)?;
                        changes = store.import(doc, &conflict.calendar_id)?;
                        let post_hash = store
                            .export_resource(&conflict.uid)
                            .map(|d| canonical_event_hash(&d))
                            .unwrap_or_default();
                        let col_state = state.collections.entry(slug).or_default();
                        col_state.items.insert(
                            uid_key,
                            SyncedItemState {
                                href: res.href,
                                etag: res.etag,
                                local_hash: post_hash,
                            },
                        );
                    }
                } else {
                    if store.find(&conflict.uid, None).is_some() {
                        changes = store.delete(&conflict.uid, EditScope::Series, Utc::now())?;
                    }
                    if let Some(col_state) = state.collections.get_mut(&slug) {
                        col_state.items.remove(&uid_key);
                    }
                }
            }
        }

        // Refresh collection sync-token after resolution so next incremental sync stays clean.
        if let Some(col_state) = state.collections.get_mut(conflict.calendar_id.as_str())
            && !col_state.collection_href.is_empty()
            && let Ok(col_url) = resolve_href(&base_url, &col_state.collection_href)
            && let Ok(fresh) = self
                .client
                .sync_collection(account, &col_url, col_state.sync_token.as_deref())
                .await
            && fresh.sync_token.is_some()
        {
            col_state.sync_token = fresh.sync_token;
        }

        if let Some(repo) = vdir
            && !changes.is_empty()
        {
            repo.persist(store, &changes)?;
        }

        Ok(changes)
    }
}

/// Deterministic content hash of an exported `IcsDocument` excluding volatile `DTSTAMP` lines.
fn canonical_event_hash(doc: &IcsDocument) -> String {
    let mut normalized = String::new();
    for line in doc.to_ics().lines() {
        if !line.starts_with("DTSTAMP:") {
            normalized.push_str(line);
            normalized.push('\n');
        }
    }
    sha256_hex(normalized.as_bytes())
}

/// Helper to reference a synced local resource cleanly.
#[must_use]
pub fn resource_ref(calendar_id: CalendarId, uid: EventUid) -> ResourceRef {
    ResourceRef { calendar_id, uid }
}
