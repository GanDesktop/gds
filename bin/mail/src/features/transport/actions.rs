//! Mutations run under the same per-account lock as synchronization. The GUI,
//! reconnect path and CLI all replay from the same durable operation journal.
use super::{Account, Protocol, cache::account_lock, worker, worker_command};
pub(crate) use crate::entities::inbox::actions::{Action, Entry, State};
use crate::{
    entities::folder_roles::{self, Mappings},
    entities::inbox::{
        Folder, Store,
        actions::{Outcome, Renamed},
    },
    shared::data::{data_dir, database_path},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{env, process::Command};

pub(crate) fn queue_actions(
    account: &Account,
    folder: &str,
    epoch: u32,
    uids: &[u32],
    action: &Action,
) -> Result<Vec<Entry>> {
    let key = account.incoming_key()?;
    let path = database_path()?;
    let _lock = account_lock(&path, &key)?;
    Store::open(&path)?.enqueue(&key, folder, epoch, uids, action)
}

/// Keep an automatic read on the same account lock as synchronization and examine
/// its own result without loading the account's full action history into the reader.
pub(crate) fn mark_opened(
    account: &Account,
    folder: &str,
    epoch: u32,
    uid: u32,
    online: bool,
) -> Result<()> {
    let key = account.incoming_key()?;
    let path = database_path()?;
    let _guard = account_lock(&path, &key)?;
    let mut store = Store::open(&path)?;
    let queued = store
        .enqueue(&key, folder, epoch, &[uid], &Action::Seen(true))?
        .pop()
        .context("Missing read action")?;
    if online && queued.state == State::Pending {
        flush_locked(super::ReadJob::foreground(account), &key, &mut store, None)?;
    }
    let current = store.action(&key, queued.id)?;
    ensure!(
        matches!(current.state, State::Applied | State::Pending),
        "Could not mark this letter as read: {}",
        current.detail
    );
    Ok(())
}

pub(crate) fn labels(
    account: &Account,
    folder: &str,
    epoch: u32,
    uids: &[u32],
) -> Result<crate::entities::inbox::labels::Choices> {
    Store::open(&database_path()?)?.label_choices(&account.incoming_key()?, folder, epoch, uids)
}
pub(crate) fn label_color(
    account: &Account,
    scope: crate::entities::inbox::labels::Scope,
    name: &str,
    color: &str,
) -> Result<()> {
    Store::open(&database_path()?)?.label_color(&account.incoming_key()?, scope, name, color)
}

pub(crate) fn action_list(account: &Account) -> Result<Vec<Entry>> {
    let key = account.incoming_key()?;
    let path = database_path()?;
    let _lock = account_lock(&path, &key)?;
    let store = Store::open(&path)?;
    store.recover_actions(&key)?;
    store.actions(&key)
}
pub(crate) fn flush_actions(account: &Account) -> Result<Vec<Entry>> {
    replay(account, None)
}
pub(crate) fn acknowledge_action(account: &Account, id: i64) -> Result<Entry> {
    let key = account.incoming_key()?;
    let path = database_path()?;
    let _lock = account_lock(&path, &key)?;
    let store = Store::open(&path)?;
    store.recover_actions(&key)?;
    store.acknowledge_action(&key, id)
}
pub(crate) fn retry_action(account: &Account, id: i64) -> Result<Vec<Entry>> {
    replay(account, Some(id))
}
fn replay(account: &Account, id: Option<i64>) -> Result<Vec<Entry>> {
    let key = account.incoming_key()?;
    let path = database_path()?;
    let _lock = account_lock(&path, &key)?;
    let mut store = Store::open(&path)?;
    store.recover_actions(&key)?;
    if let Some(id) = id {
        store.retry_action(&key, id)?;
    }
    flush_locked(super::ReadJob::foreground(account), &key, &mut store, id)?;
    if let Some(id) = id {
        Ok(vec![store.action(&key, id)?])
    } else {
        store.actions(&key)
    }
}

pub(super) fn flush_locked(
    job: super::ReadJob<'_>,
    key: &str,
    store: &mut Store,
    only: Option<i64>,
) -> Result<()> {
    let account = job.account;
    store.recover_actions(key)?;
    for entry in store.pending_actions(key)? {
        job.check()?;
        if only.is_some_and(|id| id != entry.id) {
            continue;
        }
        if matches!(entry.action, Action::Move(_))
            && !store.junk_may_move(key, &entry, || {
                super::junk::destination(account, key, store)
            })?
        {
            continue;
        }
        if matches!(entry.action, Action::Move(_))
            && store.junk_needs_original(key, entry.id)?
            && let Err(e) = super::junk::preserve(job, key, store, &entry)
        {
            job.check()?;
            store.junk_preflight_failed(
                key,
                entry.id,
                &format!("Could not keep the quarantine original: {e:#}"),
            )?;
            continue;
        }
        // A locked keyring or stale profile cannot have transmitted an IMAP command.
        let mut cmd =
            Command::new(env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into()));
        account.configure_worker(&mut cmd, Protocol::Imap)?;
        job.check()?;
        if !store.begin_action(key, entry.id)? {
            continue;
        }
        let desired = match entry.action {
            Action::Seen(v) | Action::Star(v) | Action::Label(_, _, v) => Some(v),
            _ => None,
        };
        let request = json!({"kind":entry.action.kind(),"desired":desired,"folder":entry.folder,"epoch":entry.epoch,"uid":entry.uid,
            "target":entry.target,"target_epoch":entry.target_epoch,"msgid":entry.gmail_msgid,"verify_only":entry.gmail_verify_only});
        let result = worker_command(cmd, "action", &serde_json::to_vec(&request)?)
            .and_then(|bytes| Ok(serde_json::from_slice::<Outcome>(&bytes)?));
        let result = result.unwrap_or_else(|_| Outcome {
            state: if desired.is_some() || matches!(entry.action, Action::GmailArchive(_)) {
                State::Pending
            } else {
                State::Uncertain
            },
            detail: "No acknowledgement was received from the IMAP worker".into(),
            flags: None,
            target_epoch: None,
            target_uid: None,
            target_count: None,
            local_only: false,
            gmail: None,
            gmail_verify_only: matches!(entry.action, Action::GmailArchive(_)),
        });
        store.finish_action(key, &entry, &result)?;
        if result.state == State::Pending {
            break;
        } // A disconnected account should not reconnect once per UID.
    }
    Ok(())
}

#[derive(Deserialize)]
struct FolderResult {
    folders: Vec<Folder>,
    renamed: Vec<Renamed>,
    delimiter: Option<String>,
}

pub(crate) struct FolderEdit {
    pub folders: Vec<Folder>,
    pub mappings: Result<Mappings>,
}
fn change_folder(account: &Account, request: &mut Value) -> Result<FolderEdit> {
    let key = account.incoming_key()?;
    let path = database_path()?;
    let _lock = account_lock(&path, &key)?;
    let mut store = Store::open(&path)?;
    if request["operation"] == "rename" {
        request["cached"] = json!(store.cached_names(&key)?);
    }
    let bytes = worker(
        account,
        Protocol::Imap,
        "folder-action",
        &serde_json::to_vec(request)?,
    )?;
    let result: FolderResult = serde_json::from_slice(&bytes)?;
    store.record_renames(&key, &result.renamed)?;
    store.replace_catalog(&key, &result.folders)?;
    let mappings = (|| {
        let roles = folder_roles::Store::open(&data_dir()?)?;
        if let (Some(old), Some(new)) = (request["name"].as_str(), request["new"].as_str()) {
            roles.renamed(&key, old, new, result.delimiter.as_deref())
        } else {
            roles.load(&key)
        }
    })()
    .context("The server folder change succeeded. Check the local special-folder settings.");
    Ok(FolderEdit {
        folders: result.folders,
        mappings,
    })
}

pub(crate) fn create_folder(account: &Account, name: &str) -> Result<FolderEdit> {
    change_folder(account, &mut json!({"operation":"create","name":name}))
}
pub(crate) fn rename_folder(account: &Account, old: &str, new: &str) -> Result<FolderEdit> {
    change_folder(
        account,
        &mut json!({"operation":"rename","name":old,"new":new}),
    )
}
pub(crate) fn trash_contents(account: &Account, folder: &str) -> Result<(u32, Vec<u32>)> {
    #[derive(Deserialize)]
    struct Snapshot {
        epoch: u32,
        uids: Vec<u32>,
    }
    let key = account.incoming_key()?;
    let path = database_path()?;
    let _lock = account_lock(&path, &key)?;
    let events = worker(
        account,
        Protocol::Imap,
        "folder-action",
        &serde_json::to_vec(&json!({"operation":"snapshot","name":folder}))?,
    )?;
    let snapshot: Snapshot = serde_json::from_slice(&events).context("Invalid mailbox snapshot")?;
    ensure!(
        snapshot.epoch != 0 && !snapshot.uids.contains(&0),
        "Invalid mailbox identities"
    );
    Ok((snapshot.epoch, snapshot.uids))
}

/// A local original has already been committed. Repeating the cross-store operation must reuse its remote intent.
pub(crate) fn archive_removal(
    account: &Account,
    folder: &str,
    epoch: u32,
    uid: u32,
    target: &str,
    online: bool,
) -> Result<Entry> {
    let key = account.incoming_key()?;
    let path = database_path()?;
    let _lock = account_lock(&path, &key)?;
    let mut store = Store::open(&path)?;
    store.recover_actions(&key)?;
    let action = Action::Trash(target.into());
    let previous = store.last_trash(&key, folder, epoch, uid, target)?;
    let entry = match previous {
        Some(entry) => entry,
        None => store
            .enqueue(&key, folder, epoch, &[uid], &action)?
            .pop()
            .context("Missing trash journal entry")?,
    };
    if online && entry.state == State::Pending {
        flush_locked(
            super::ReadJob::foreground(account),
            &key,
            &mut store,
            Some(entry.id),
        )?;
        return store.action(&key, entry.id);
    }
    Ok(entry)
}
