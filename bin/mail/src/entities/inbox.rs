//! Persistent IMAP pages. Call from a blocking task with the account's stable,
//! password-free identifier and the mailbox name returned by IMAP.
use std::{path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior};

pub(crate) mod conversation;
pub(crate) mod maintenance;
pub(crate) mod notifications;
pub(crate) mod reminders;
pub(crate) mod rules;
pub(crate) mod search;
pub(crate) mod sync;

pub(crate) mod actions;
pub(crate) mod download;
mod evict;
mod mailboxes;
pub(crate) use mailboxes::{CachedPage, Folder, SearchBatch, Update};

pub(crate) mod junk;
pub(crate) mod labels;
pub(crate) mod listing;

pub(crate) const SCHEMA_VERSION: i32 = 17;

#[cfg(feature = "mail-e2e")]
pub(crate) use mailboxes::test_support::SeedMessage;
#[cfg(test)]
pub(crate) use mailboxes::test_support::{RawMessage, Snapshot};

pub struct Store {
    db: Connection,
}

impl Store {
    /// Open the database inside the caller's private application data directory.
    ///
    /// # Errors
    /// Reports database open, configuration and schema initialization failures.
    pub fn open(path: &Path) -> Result<Self> {
        let mut db = Connection::open(path).context("open mailbox database")?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "foreign_keys", true)?;
        if schema_version(&db)? < SCHEMA_VERSION {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // A second process may have initialized the database while we waited for the lock.
            let version = schema_version(&tx)?;
            if version == 0 {
                tx.execute_batch(include_str!("inbox/schema.sql"))?;
            }
            if version < 2 {
                tx.execute_batch(include_str!("inbox/v2.sql"))?;
            }
            if version < 3 {
                tx.execute_batch(include_str!("inbox/v3.sql"))?;
            }
            if version < 4 {
                tx.execute_batch(include_str!("inbox/v4.sql"))?;
            }
            if version < 5 {
                tx.execute_batch(include_str!("inbox/v5.sql"))?;
            }
            if version < 6 {
                tx.execute_batch(include_str!("inbox/v6.sql"))?;
            }
            if version < 7 {
                tx.execute_batch(include_str!("inbox/v7.sql"))?;
            }
            if version < 8 {
                tx.execute_batch(include_str!("inbox/v8.sql"))?;
            }
            if version < 9 {
                tx.execute_batch(include_str!("inbox/v9.sql"))?;
            }
            if version < 10 {
                tx.execute_batch(include_str!("inbox/v10.sql"))?;
            }
            if version < 11 {
                tx.execute_batch(include_str!("inbox/v11.sql"))?;
            }
            if version < 12 {
                tx.execute_batch(include_str!("inbox/v12.sql"))?;
            }
            if version < 13 {
                tx.execute_batch(include_str!("inbox/v13.sql"))?;
            }
            if version < 14 {
                tx.execute_batch(include_str!("inbox/v14.sql"))?;
            }
            if version < 15 {
                tx.execute_batch(include_str!("inbox/v15.sql"))?;
            }
            if version < 16 {
                tx.execute_batch(include_str!("inbox/v16.sql"))?;
            }
            if version < 17 {
                tx.execute_batch(include_str!("inbox/v17.sql"))?;
            }
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        }
        Ok(Self { db })
    }
}

fn schema_version(db: &Connection) -> Result<i32> {
    let version = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    ensure!(
        (0..=SCHEMA_VERSION).contains(&version),
        "Unsupported mailbox database version {version} (supported through {SCHEMA_VERSION})"
    );
    Ok(version)
}

pub(crate) fn normalized_folder<'a>(account: &str, folder: &'a str) -> Result<&'a str> {
    ensure!(
        !account.is_empty() && !folder.is_empty(),
        "empty IMAP account or folder"
    );
    Ok(if folder.eq_ignore_ascii_case("INBOX") {
        "INBOX"
    } else {
        folder
    })
}

#[cfg(test)]
mod tests;
