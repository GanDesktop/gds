//! `VTODO` two-way reconciliation helpers used by [`super::CalDavSyncEngine`].

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::str::FromStr;

use url::Url;

use super::super::super::model::{CalendarId, EventUid};
use super::super::super::todos::{TodoItem, TodoRepository};
use super::super::super::vdir::sanitize_uid_filename;
use super::super::{
    CalDavAccount, CalDavClient, CalDavError, RemoteCollection, RemoteEventResource, resolve_href,
    sha256_hex,
};
use super::{CollectionSyncState, SyncConflict, SyncReport, SyncedItemState};

/// Returns `true` when raw iCalendar text contains a `BEGIN:VTODO` component line.
pub(super) fn contains_vtodo(ics_raw: &str) -> bool {
    ics_raw
        .lines()
        .any(|line| line.trim().eq_ignore_ascii_case("BEGIN:VTODO"))
}

/// Deterministic SHA-256 hash of a serialized `VTODO` excluding volatile `DTSTAMP` lines.
pub(super) fn canonical_todo_hash(todo: &TodoItem) -> String {
    let mut normalized = String::new();
    for line in todo.to_ics().lines() {
        if !line.starts_with("DTSTAMP:") {
            normalized.push_str(line);
            normalized.push('\n');
        }
    }
    sha256_hex(normalized.as_bytes())
}

pub(super) struct TodoSyncBatch {
    local_uids: HashSet<EventUid>,
    local_hashes: HashMap<String, (EventUid, TodoItem, String)>,
    pub(super) href_to_uid: HashMap<String, String>,
    handled_remote_uids: HashSet<String>,
    conflicted_uids: HashSet<String>,
}

impl TodoSyncBatch {
    pub(super) fn new(
        todos: &[TodoItem],
        slug: &CalendarId,
        col_state: &CollectionSyncState,
    ) -> Self {
        let mut local_uids = HashSet::new();
        let mut local_hashes = HashMap::new();
        for item in todos.iter().filter(|t| &t.calendar_id == slug) {
            let hash = canonical_todo_hash(item);
            local_uids.insert(item.uid.clone());
            local_hashes.insert(
                item.uid.as_str().to_owned(),
                (item.uid.clone(), item.clone(), hash),
            );
        }
        let href_to_uid = col_state
            .todo_items
            .iter()
            .map(|(uid, state)| (state.href.clone(), uid.clone()))
            .collect();
        Self {
            local_uids,
            local_hashes,
            href_to_uid,
            handled_remote_uids: HashSet::new(),
            conflicted_uids: HashSet::new(),
        }
    }

    pub(super) fn apply_remote_todo(
        &mut self,
        res: &RemoteEventResource,
        remote_slug: &CalendarId,
        todos: &mut Vec<TodoItem>,
        vdir_root: Option<&Path>,
        col_state: &mut CollectionSyncState,
        report: &mut SyncReport,
    ) -> Result<(), CalDavError> {
        let parsed = TodoItem::parse_ics(res.ics_raw.as_bytes(), remote_slug)?;
        let Some(item) = parsed.into_iter().next() else {
            return Ok(());
        };
        let uid = item.uid.clone();
        let uid_key = uid.as_str().to_owned();
        self.handled_remote_uids.insert(uid_key.clone());

        let locally_dirty = match (
            col_state.todo_items.get(&uid_key),
            self.local_hashes.get(&uid_key),
        ) {
            (Some(prev), Some((_, _, cur_hash))) => cur_hash != &prev.local_hash,
            (None, Some(_)) => true,
            _ => false,
        };
        if locally_dirty {
            let local_etag = col_state
                .todo_items
                .get(&uid_key)
                .map(|s| s.etag.clone())
                .unwrap_or_default();
            report.conflicts.push(SyncConflict {
                calendar_id: remote_slug.clone(),
                uid,
                href: res.href.clone(),
                local_etag,
                remote_etag: Some(res.etag.clone()),
            });
            self.conflicted_uids.insert(uid_key);
            return Ok(());
        }

        if let Some(root) = vdir_root {
            TodoRepository::save_to_vdir(root, &item)?;
        }
        if let Some(existing) = todos.iter_mut().find(|t| t.uid == item.uid) {
            *existing = item.clone();
        } else {
            todos.push(item.clone());
        }
        let post_hash = canonical_todo_hash(&item);
        col_state.todo_items.insert(
            uid_key,
            SyncedItemState {
                href: res.href.clone(),
                etag: res.etag.clone(),
                local_hash: post_hash,
            },
        );
        report.todos_pulled += 1;
        Ok(())
    }

    pub(super) fn apply_remote_delete(
        &mut self,
        href: &str,
        remote_slug: &CalendarId,
        todos: &mut Vec<TodoItem>,
        vdir_root: Option<&Path>,
        col_state: &mut CollectionSyncState,
        report: &mut SyncReport,
    ) -> Result<bool, CalDavError> {
        let Some(uid_key) = self.href_to_uid.get(href).cloned() else {
            return Ok(false);
        };
        self.handled_remote_uids.insert(uid_key.clone());
        let Ok(uid) = EventUid::from_str(&uid_key) else {
            return Ok(true);
        };
        let locally_dirty = match (
            col_state.todo_items.get(&uid_key),
            self.local_hashes.get(&uid_key),
        ) {
            (Some(prev), Some((_, _, cur_hash))) => cur_hash != &prev.local_hash,
            _ => false,
        };
        if locally_dirty {
            let local_etag = col_state
                .todo_items
                .get(&uid_key)
                .map(|s| s.etag.clone())
                .unwrap_or_default();
            report.conflicts.push(SyncConflict {
                calendar_id: remote_slug.clone(),
                uid,
                href: href.to_owned(),
                local_etag,
                remote_etag: None,
            });
            self.conflicted_uids.insert(uid_key);
            return Ok(true);
        }
        if let Some(pos) = todos
            .iter()
            .position(|t| t.calendar_id == *remote_slug && t.uid == uid)
        {
            todos.remove(pos);
            if let Some(root) = vdir_root {
                TodoRepository::delete_from_vdir(root, remote_slug, &uid)?;
            }
            report.todos_deleted_local += 1;
        }
        col_state.todo_items.remove(&uid_key);
        Ok(true)
    }

    pub(super) async fn push_local_changes(
        &self,
        client: &CalDavClient,
        account: &CalDavAccount,
        base_url: &Url,
        remote: &RemoteCollection,
        col_state: &mut CollectionSyncState,
        report: &mut SyncReport,
    ) -> Result<(), CalDavError> {
        let mut to_push: Vec<(String, EventUid, String, String)> = self
            .local_hashes
            .iter()
            .filter(|(uid_key, _)| {
                !self.handled_remote_uids.contains(*uid_key)
                    && !self.conflicted_uids.contains(*uid_key)
            })
            .filter(|(uid_key, (_, _, cur_hash))| {
                col_state
                    .todo_items
                    .get(*uid_key)
                    .is_none_or(|prev| prev.local_hash != *cur_hash)
            })
            .map(|(k, (uid, item, hash))| (k.clone(), uid.clone(), item.to_ics(), hash.clone()))
            .collect();
        to_push.sort_by(|a, b| a.0.cmp(&b.0));

        for (uid_key, uid, ics, cur_hash) in to_push {
            let existing = col_state.todo_items.get(&uid_key).cloned();
            let href = match &existing {
                Some(prev) => prev.href.clone(),
                None => format!(
                    "{}/{}.ics",
                    remote.href.trim_end_matches('/'),
                    sanitize_uid_filename(&uid)
                ),
            };
            let resource_url = resolve_href(base_url, &href)?;
            match client
                .put_event(
                    account,
                    &resource_url,
                    &ics,
                    existing.as_ref().map(|e| e.etag.as_str()),
                )
                .await
            {
                Ok(new_etag) => {
                    col_state.todo_items.insert(
                        uid_key,
                        SyncedItemState {
                            href,
                            etag: new_etag,
                            local_hash: cur_hash,
                        },
                    );
                    report.todos_pushed += 1;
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
                Err(err) => return Err(err),
            }
        }

        let locally_deleted: Vec<(String, SyncedItemState)> = col_state
            .todo_items
            .iter()
            .filter(|(uid_key, _)| {
                !self.handled_remote_uids.contains(*uid_key)
                    && !self.conflicted_uids.contains(*uid_key)
                    && !self
                        .local_uids
                        .iter()
                        .any(|u| u.as_str() == uid_key.as_str())
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        for (uid_key, prev) in locally_deleted {
            let resource_url = resolve_href(base_url, &prev.href)?;
            match client
                .delete_event(account, &resource_url, Some(&prev.etag))
                .await
            {
                Ok(()) => {
                    col_state.todo_items.remove(&uid_key);
                    report.todos_deleted_remote += 1;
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
                Err(err) => return Err(err),
            }
        }

        Ok(())
    }
}
