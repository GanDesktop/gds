//! A failed fetch leaves the last completed IMAP snapshot available offline.
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::fs::OpenOptions;

use super::{Inbox, configured_account_key, fetch_inbox};
use crate::{
    entities::{inbox::Store, message::Message},
    shared::data::database_path,
};

const PAGE_SIZE: usize = 20;
const FOLDER: &str = "INBOX";

pub(crate) struct Page {
    pub messages: Vec<Message>,
    pub next_before: Option<u32>,
    pub uid_validity: u32,
    pub mailbox_count: u32,
    pub skipped: usize,
}

pub(crate) fn synchronize() -> Result<Inbox> {
    // Serialize the fetch as well as the commit, including concurrent CLI and GUI refreshes.
    // A late response from a previous UIDVALIDITY must not roll the cache back.
    let path = database_path()?;
    let account = configured_account_key()?;
    let lock_name = format!("sync-{:x}.lock", Sha256::digest(account.as_bytes()));
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_file_name(lock_name))?;
    lock.lock()
        .context("Could not lock this mailbox for refresh")?;
    let inbox = fetch_inbox()?;
    Store::open(&path)?.apply_page(
        &inbox.account_key,
        &inbox.folder,
        inbox.uid_validity,
        inbox.mailbox_count,
        &inbox.messages,
    )?;
    Ok(inbox)
}

pub(crate) fn load(before: Option<u32>) -> Result<Option<Page>> {
    let account = configured_account_key()?;
    let store = Store::open(&database_path()?)?;
    let Some(mut snapshot) = store.read(&account, FOLDER, before, PAGE_SIZE + 1)? else {
        return Ok(None);
    };
    let more = snapshot.messages.len() > PAGE_SIZE;
    snapshot.messages.truncate(PAGE_SIZE);
    let next_before = snapshot.messages.last().filter(|_| more).map(|m| m.uid);
    let mut skipped = 0;
    let messages = snapshot
        .messages
        .into_iter()
        .filter_map(|raw| match Message::parse(&raw.raw) {
            Ok(mut message) => {
                message.remote_id = Some((snapshot.uid_validity, raw.uid));
                Some(message)
            }
            Err(_) => {
                skipped += 1;
                None
            }
        })
        .collect();
    Ok(Some(Page {
        messages,
        next_before,
        uid_validity: snapshot.uid_validity,
        mailbox_count: snapshot.mailbox_count,
        skipped,
    }))
}

pub(crate) fn refresh() -> Result<Page> {
    let inbox = synchronize()?;
    let mut page = load(None)?.context("Missing inbox after synchronization")?;
    page.skipped += inbox.skipped;
    Ok(page)
}
