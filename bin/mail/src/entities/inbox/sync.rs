//! Persist a notification cursor independently of historical paging and folder selection.
use super::{Store, normalized_folder};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
pub(crate) struct Preferences {
    pub push: bool,
    pub interval_seconds: u32,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            push: true,
            interval_seconds: 60,
        }
    }
}
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Receipt {
    pub epoch: u32,
    pub high: u32,
    pub count: u32,
    pub at: i64,
    pub new: u32,
}

impl Store {
    pub(crate) fn monitor_preferences(&self, account: &str) -> Result<Preferences> {
        Ok(self
            .db
            .query_row(
                "SELECT push,interval_seconds FROM imap_sync_preferences WHERE account=?",
                [account],
                |r| {
                    Ok(Preferences {
                        push: r.get(0)?,
                        interval_seconds: r.get(1)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }
    pub(crate) fn save_monitor_preferences(&self, account: &str, p: Preferences) -> Result<()> {
        ensure!(
            (1..=86400).contains(&p.interval_seconds),
            "Poll interval must be between 1 and 86400 seconds"
        );
        self.db.execute(
            "INSERT OR REPLACE INTO imap_sync_preferences VALUES(?,?,?)",
            params![account, p.push, p.interval_seconds],
        )?;
        Ok(())
    }
    pub(crate) fn last_sync(&self, account: &str, folder: &str) -> Result<Option<i64>> {
        Ok(self
            .db
            .query_row(
                "SELECT succeeded FROM imap_sync_receipts WHERE account=? AND folder=?",
                params![account, normalized_folder(account, folder)?],
                |r| r.get(0),
            )
            .optional()?)
    }
    pub(crate) fn complete_sync(
        &mut self,
        account: &str,
        folder: &str,
        head: bool,
        desktop_alerts: bool,
    ) -> Result<Receipt> {
        let folder = normalized_folder(account, folder)?;
        let can_notify = head && folder == "INBOX";
        let has_options: bool = can_notify
            && self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='conversation_options')",
                [],
                |r| r.get::<_, bool>(0),
            )?
            && self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM conversation_options WHERE account=? AND enabled)",
                [account],
                |r| r.get::<_, bool>(0),
            )?;
        if has_options {
            self.prepare_conversations(account)?;
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (epoch, highest, count, at): (u32, u32, u32, i64) = tx.query_row(
            "SELECT uid_validity,coalesce(synced_through_uid,0),server_count,unixepoch()
             FROM imap_folders WHERE account=? AND folder=?",
            params![account, folder],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let previous = tx
            .query_row(
                "SELECT uid_validity,high FROM imap_sync_receipts WHERE account=? AND folder=?",
                params![account, folder],
                |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)),
            )
            .optional()?;
        let old = previous
            .filter(|(prev, _)| *prev == epoch)
            .map(|(_, uid)| uid);
        let high = if head {
            highest.max(old.unwrap_or(0))
        } else {
            old.unwrap_or(highest)
        };
        let (new, latest): (u32, Option<u32>) = if can_notify
            && let Some(prior) = old.filter(|uid| *uid < high)
        {
            let sql = if has_options {
                include_str!("sync/arrivals.sql")
            } else {
                "SELECT count(*), max(uid) FROM imap_effective_headers WHERE account=? AND folder=?
                 AND uid_validity=? AND uid>? AND uid<=?
                 AND NOT EXISTS (SELECT 1 FROM json_each(flags) WHERE lower(value)=?6)"
            };
            tx.query_row(
                sql,
                params![account, folder, epoch, prior, high, r"\seen"],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?
        } else {
            (0, None)
        };
        if desktop_alerts && let Some(uid) = latest {
            super::notifications::enqueue(&tx, account, folder, epoch, uid, new)?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO imap_sync_receipts VALUES(?,?,?,?,?)",
            params![account, folder, epoch, high, at],
        )?;
        tx.commit()?;
        Ok(Receipt {
            epoch,
            high,
            count,
            at,
            new,
        })
    }
}

#[cfg(test)]
mod tests;
