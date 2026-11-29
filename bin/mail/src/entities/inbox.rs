//! Persistent IMAP pages. Call from a blocking task with the account's stable,
//! password-free identifier and the mailbox name returned by IMAP.
use std::{path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

const SCHEMA_VERSION: i32 = 1;

#[derive(Debug, PartialEq, Eq)]
pub struct RawMessage {
    pub uid: u32,
    pub raw: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub uid_validity: u32,
    /// Most recent successful SELECT count, including messages outside the cached pages.
    pub mailbox_count: u32,
    /// Cached messages in descending UID order.
    pub messages: Vec<RawMessage>,
}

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
        if schema_version(&db)? == 0 {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // A second process may have initialized the database while we waited for the lock.
            if schema_version(&tx)? == 0 {
                tx.execute_batch(include_str!("inbox/schema.sql"))?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            tx.commit()?;
        }
        Ok(Self { db })
    }

    /// Commit a successfully fetched page. A zero SELECT count authoritatively clears the
    /// mailbox. A partial or fully skipped page preserves other UIDs from the same epoch.
    ///
    /// # Errors
    /// Rejects invalid scope, UID or count data and rolls back database write failures.
    pub fn apply_page(
        &mut self,
        account: &str,
        folder: &str,
        uid_validity: u32,
        mailbox_count: u32,
        messages: &[RawMessage],
    ) -> Result<()> {
        let folder = normalized_folder(account, folder)?;
        ensure!(uid_validity != 0, "IMAP UIDVALIDITY must be nonzero");
        ensure!(
            messages.len() <= mailbox_count as usize,
            "IMAP page exceeded the selected mailbox count"
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Cascading this deletion drops only the previous epoch for this account and folder.
        tx.execute(
            "DELETE FROM imap_folders WHERE account = ?1 AND folder = ?2 AND uid_validity <> ?3",
            params![account, folder, uid_validity],
        )?;
        tx.execute(
            "INSERT INTO imap_folders (account, folder, uid_validity, server_count)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(account, folder) DO UPDATE SET server_count = excluded.server_count",
            params![account, folder, uid_validity, mailbox_count],
        )?;
        if mailbox_count == 0 {
            tx.execute(
                "DELETE FROM imap_messages WHERE account = ?1 AND folder = ?2",
                params![account, folder],
            )?;
        } else {
            let mut save = tx.prepare(
                "INSERT INTO imap_messages (account, folder, uid_validity, uid, raw)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(account, folder, uid_validity, uid) DO UPDATE SET raw = excluded.raw
                 WHERE imap_messages.raw <> excluded.raw",
            )?;
            for message in messages {
                ensure!(message.uid != 0, "IMAP message UID must be nonzero");
                save.execute(params![
                    account,
                    folder,
                    uid_validity,
                    message.uid,
                    &message.raw
                ])?;
            }
        }
        tx.commit().context("commit mailbox page")
    }

    /// Read a consistent page without a network connection. Pass the oldest returned UID as
    /// `before_uid` to continue within the same epoch. None means this mailbox has never synced.
    ///
    /// # Errors
    /// Reports invalid scope, out-of-range page size and database read failures.
    pub fn read(
        &self,
        account: &str,
        folder: &str,
        before_uid: Option<u32>,
        limit: usize,
    ) -> Result<Option<Snapshot>> {
        let folder = normalized_folder(account, folder)?;
        let limit = i64::try_from(limit).context("mailbox page size is too large")?;
        let upper = before_uid.map_or(i64::from(u32::MAX) + 1, i64::from);
        // Another process can replace the epoch while the reader is open. Headers and bodies
        // must correspond to the same committed state, including a successfully empty mailbox.
        let tx = self.db.unchecked_transaction()?;
        let metadata = tx.query_row(
            "SELECT uid_validity, server_count FROM imap_folders WHERE account = ?1 AND folder = ?2",
            params![account, folder],
            |row| Ok((row.get::<_, u32>(0)?, row.get::<_, u32>(1)?)),
        ).optional()?;
        let Some((uid_validity, mailbox_count)) = metadata else {
            return Ok(None);
        };
        let messages = tx
            .prepare(
                "SELECT uid, raw FROM imap_messages
             WHERE account = ?1 AND folder = ?2 AND uid_validity = ?3 AND uid < ?4
             ORDER BY uid DESC LIMIT ?5",
            )?
            .query_map(
                params![account, folder, uid_validity, upper, limit],
                |row| {
                    Ok(RawMessage {
                        uid: row.get(0)?,
                        raw: row.get(1)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        tx.commit()?;
        Ok(Some(Snapshot {
            uid_validity,
            mailbox_count,
            messages,
        }))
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

fn normalized_folder<'a>(account: &str, folder: &'a str) -> Result<&'a str> {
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
