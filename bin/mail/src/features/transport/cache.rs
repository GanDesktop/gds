//! Folder identity, remote UID reconciliation and bounded offline pages.
mod sync;

use anyhow::{Context, Result, ensure};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    path::Path,
};

use super::{Account, Control, Protocol, ReadJob, worker};
use crate::{
    entities::{
        inbox::{
            CachedPage, Folder, Store,
            listing::{Order, Position, Range},
        },
        message::Message,
    },
    shared::data::database_path,
};

pub(crate) const PAGE_SIZE: usize = 20;

pub(crate) struct Page {
    pub messages: Vec<Message>,
    pub next_before: Option<u32>,
    pub uid_validity: u32,
    pub mailbox_count: u32,
    pub skipped: usize,
    pub unavailable_pins: Vec<String>,
}

impl Page {
    /// The requested original can be displayed from memory even with a zero disk budget.
    pub(crate) fn display_original(&mut self, epoch: u32, uid: u32, raw: &[u8]) -> Result<()> {
        if let Some(item) = self
            .messages
            .iter_mut()
            .find(|m| m.remote_id == Some((epoch, uid)) && !m.body_cached)
        {
            let mut original = Message::parse(raw)?;
            original.remote_id = item.remote_id;
            original.local_id = item.local_id.take();
            original.flags = std::mem::take(&mut item.flags);
            original.labels = std::mem::take(&mut item.labels);
            original.body_cached = true;
            *item = original;
        }
        Ok(())
    }
}

pub(super) fn account_lock(path: &Path, account: &str) -> Result<File> {
    lock_for_read(path, account, None)
}
fn lock_for_read(path: &Path, account: &str, control: Option<&Control>) -> Result<File> {
    // CLI and GUI share this lock, including LIST, UIDVALIDITY checks and the final commit.
    let name = format!("sync-{:x}.lock", Sha256::digest(account.as_bytes()));
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_file_name(name))?;
    if let Some(task) = control {
        loop {
            task.check()?;
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(50))
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
            }
        }
    } else {
        lock.lock()
            .context("Could not lock this mailbox for refresh")?;
    }
    Ok(lock)
}

pub(crate) fn purge_received(account: &str) -> Result<()> {
    let path = database_path()?;
    let _guard = account_lock(&path, account)?;
    super::sieve::clear(account)?;
    let ews = super::ews::path(account)?;
    if ews.try_exists()? {
        std::fs::remove_file(ews)?;
    }
    let graph = super::graph::path(account)?;
    if graph.try_exists()? {
        std::fs::remove_file(&graph)?;
    }
    let mirror = super::jmap::mirror_path(account)?;
    if mirror.try_exists()? {
        // Queued or uncertain sends retain their server object references.
        let mut db = rusqlite::Connection::open(mirror)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch("DROP TABLE IF EXISTS emails; DROP TABLE IF EXISTS members; DROP TABLE IF EXISTS boxes;")?;
        tx.execute("DELETE FROM meta WHERE k IN ('state','syncMode')", [])?;
        tx.commit()?;
    }
    if path.exists() {
        Store::open(&path)?.purge_received(account)?;
    }
    Ok(())
}

pub(crate) fn folders(connection: &Account, remote: bool) -> Result<Vec<Folder>> {
    let path = database_path()?;
    let account = connection.incoming_key()?;
    let mut store = Store::open(&path)?;
    if remote {
        let _guard = account_lock(&path, &account)?;
        let folders: Vec<Folder> =
            serde_json::from_slice(&worker(connection, Protocol::Imap, "folders", b"{}")?)?;
        store.replace_catalog(&account, &folders)?;
        return Ok(folders);
    }
    store.catalogs(&account)
}

pub(crate) fn page(
    connection: &Account,
    folder: &str,
    before: Option<u32>,
    show_remote_history: bool,
) -> Result<Option<Page>> {
    let account = connection.incoming_key()?;
    let store = Store::open(&database_path()?)?;
    let Some(snapshot) = store.cached_page(&account, folder, before, PAGE_SIZE)? else {
        return Ok(None);
    };
    let can_continue = snapshot.older_local || (show_remote_history && snapshot.older_remote);
    let next_before = snapshot
        .items
        .last()
        .filter(|_| can_continue)
        .map(|m| m.uid);
    Ok(Some(decode_page(
        &store,
        &account,
        folder,
        snapshot,
        next_before,
    )?))
}

pub(crate) fn ordered_page(
    connection: &Account,
    folder: &str,
    order: Order,
    position: Position,
) -> Result<Option<(Page, Range)>> {
    let account = connection.incoming_key()?;
    let mut store = Store::open(&database_path()?)?;
    store
        .ordered_page(&account, folder, order, position, PAGE_SIZE)?
        .map(|(page, range)| Ok((decode_page(&store, &account, folder, page, None)?, range)))
        .transpose()
}

fn decode_page(
    store: &Store,
    account: &str,
    folder: &str,
    snapshot: CachedPage,
    next_before: Option<u32>,
) -> Result<Page> {
    let folder = crate::entities::inbox::normalized_folder(account, folder)?;
    let mut messages = Vec::with_capacity(snapshot.items.len());
    let mut skipped = 0;
    for item in snapshot.items {
        let Ok(mut message) = Message::parse(&item.raw) else {
            skipped += 1;
            continue;
        };
        message.remote_id = Some((snapshot.epoch, item.uid));
        message.local_id = Some(item.local_id);
        message.body_cached = item.complete;
        message.flags = item.flags;
        message.labels = store.tags(account, folder, snapshot.epoch, item.uid)?;
        messages.push(message);
    }
    Ok(Page {
        messages,
        next_before,
        uid_validity: snapshot.epoch,
        mailbox_count: snapshot.count,
        skipped,
        unavailable_pins: Vec::new(),
    })
}

pub(crate) fn refresh_folder(
    connection: &Account,
    folder: &str,
    before: Option<u32>,
) -> Result<Page> {
    refresh(ReadJob::foreground(connection), folder, before)
}

pub(super) fn refresh(job: ReadJob<'_>, folder: &str, before: Option<u32>) -> Result<Page> {
    let connection = job.account;
    let account = connection.incoming_key()?;
    let path = database_path()?;
    let _guard = lock_for_read(&path, &account, job.control)?;
    let mut store = Store::open(&path)?;
    super::actions::flush_locked(job, &account, &mut store, None)?;
    let cursor = refresh_headers(job, &account, folder, before, &mut store)?;
    let unavailable = if before.is_none() {
        super::download::refresh_locked(job, &account, folder, &mut store)?
    } else {
        Vec::new()
    };
    let mut current =
        page(connection, folder, cursor, true)?.context("Mailbox missing after synchronization")?;
    current.unavailable_pins = unavailable;
    Ok(current)
}

pub(super) fn refresh_headers(
    job: ReadJob<'_>,
    account: &str,
    folder: &str,
    before: Option<u32>,
    store: &mut Store,
) -> Result<Option<u32>> {
    let next = sync::sync_pages(
        store,
        account,
        folder,
        before,
        |request| job.read("sync", request),
        |count| job.committed_page(folder, count),
    )?;
    store.expire_junk_copies(account)?;
    if store.junk_has_arrivals(account)? {
        let dest = super::junk::destination(job.account, account, store)?;
        store.junk_arrivals(account, dest.as_deref())?;
    }
    if store.has_pending_rules(account)? || store.junk_has_moves(account)? {
        super::actions::flush_locked(job, account, store, None)?;
    }
    Ok(next)
}

/// Each logical message can have copies in several folders. Prefer any cached
/// copy before asking the server, and fetch at most one original at a time.
pub(crate) fn conversation_originals(
    account: &Account,
    rows: Vec<Vec<crate::entities::inbox::conversation::Location>>,
    online: bool,
) -> Result<impl Iterator<Item = Result<std::sync::Arc<[u8]>>> + '_> {
    let key = account.incoming_key()?;
    let db = Store::open(&database_path()?)?;
    Ok(rows.into_iter().map(move |copies| {
        for at in &copies {
            if let Some(raw) = db.raw_body(&key, &at.folder, at.epoch, at.uid)? {
                return Ok(raw.into());
            }
        }
        ensure!(online, "A message body is unavailable offline");
        let mut last = anyhow::anyhow!("No copy of this message is available");
        for at in copies {
            match body(account, &at.folder, at.epoch, at.uid, true) {
                Ok(raw) => return Ok(raw.into()),
                Err(error) => last = error,
            }
        }
        Err(last)
    }))
}

pub(crate) fn body(
    connection: &Account,
    folder: &str,
    epoch: u32,
    uid: u32,
    remote: bool,
) -> Result<Vec<u8>> {
    body_transfer(connection, folder, epoch, uid, remote, None)
}

pub(crate) fn body_transfer(
    connection: &Account,
    folder: &str,
    epoch: u32,
    uid: u32,
    remote: bool,
    progress: Option<&crate::shared::transfer::Control>,
) -> Result<Vec<u8>> {
    let account = connection.incoming_key()?;
    let path = database_path()?;
    let mut store = Store::open(&path)?;
    if let Some(raw) = store.raw_body(&account, folder, epoch, uid)? {
        return Ok(raw);
    }
    ensure!(remote, "Message body is not available offline");
    let _guard = account_lock(&path, &account)?;
    if let Some(raw) = store.raw_body(&account, folder, epoch, uid)? {
        return Ok(raw);
    }
    let raw = if let Some(control) = progress.filter(|_| !connection.object_mail()) {
        let letter = super::attachments::Letter {
            account: connection.clone(),
            folder: folder.to_owned(),
            epoch,
            uid,
        };
        let raw = letter.body(control)?;
        control.commit()?;
        raw
    } else {
        let revision = if connection.object_mail() {
            store.object_revision(&account, folder, epoch, uid)?
        } else {
            None
        };
        worker(
            connection,
            Protocol::Imap,
            "body",
            &serde_json::to_vec(
                &json!({"folder":folder,"epoch":epoch,"uid":uid,"object_revision":revision}),
            )?,
        )?
    };
    if connection.object_mail()
        && let Some(control) = progress
    {
        control.commit()?;
    }
    store.save_body(&account, folder, epoch, uid, &raw)?;
    super::download::clean_locked(ReadJob::foreground(connection), &account, &mut store)?;
    Ok(raw)
}

pub(crate) fn set_subscription(
    connection: &Account,
    folder: &str,
    subscribed: bool,
) -> Result<Vec<Folder>> {
    let path = database_path()?;
    let account = connection.incoming_key()?;
    let _guard = account_lock(&path, &account)?;
    let name = if folder.eq_ignore_ascii_case("INBOX") {
        "INBOX"
    } else {
        folder
    };
    let request = serde_json::to_vec(&json!({"folder":name,"subscribed":subscribed}))?;
    let folders: Vec<Folder> = serde_json::from_slice(&worker(
        connection,
        Protocol::Imap,
        "subscription",
        &request,
    )?)?;
    let confirmed = folders
        .iter()
        .any(|item| item.name == name && item.subscribed == Some(subscribed));
    Store::open(&path)?.replace_catalog(&account, &folders)?;
    ensure!(
        confirmed,
        "The server did not confirm the requested subscription state"
    );
    Ok(folders)
}

pub(crate) fn clear_bodies(connection: &Account, folder: &str) -> Result<usize> {
    let path = database_path()?;
    let account = connection.incoming_key()?;
    let _guard = account_lock(&path, &account)?;
    Store::open(&path)?.evict_bodies(&account, folder)
}
