//! Track the newest synchronized INBOX UID separately from opening a conversation.
//! Loading historical pages, resetting UIDVALIDITY or encountering a duplicate copy
//! must not replay earlier notices.
use super::Store;
use anyhow::Result;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use std::collections::HashSet;

pub(super) fn subscribe(tx: &Transaction<'_>, account: &str) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO conversation_notification_cursor(account,epoch,last_uid)
        SELECT f.account,f.uid_validity,coalesce(max(h.uid),0)
        FROM imap_folders f LEFT JOIN imap_headers h USING(account,folder,uid_validity)
        WHERE f.account=?1 AND f.folder='INBOX' GROUP BY f.account,f.uid_validity",
        [account],
    )?;
    Ok(())
}

impl Store {
    pub(crate) fn conversation_notices(&mut self, account: &str) -> Result<Vec<String>> {
        let ready:bool = self.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='conversation_notification_cursor')",[],|r|r.get(0))?;
        if !ready || !self.db.query_row("SELECT EXISTS(SELECT 1 FROM conversation_options WHERE account=?1 AND property='watched' AND enabled)",[account],|r|r.get::<_,bool>(0))? {
            return Ok(Vec::new());
        }
        self.prepare_conversations(account)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old: Option<(u32, u32)> = tx
            .query_row(
                "SELECT epoch,last_uid FROM conversation_notification_cursor WHERE account=?1",
                [account],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let now:Option<(u32,u32)> = tx.query_row("SELECT f.uid_validity,coalesce(max(h.uid),0) FROM imap_folders f LEFT JOIN imap_headers h USING(account,folder,uid_validity)
            WHERE f.account=?1 AND f.folder='INBOX' GROUP BY f.uid_validity",[account],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let Some((epoch, newest)) = now else {
            return Ok(Vec::new());
        };
        // Deletion of the newest message does not move the high-water mark backwards.
        let before = old
            .filter(|(old_epoch, _)| *old_epoch == epoch)
            .map(|(_, uid)| uid);
        tx.execute(
            "INSERT OR REPLACE INTO conversation_notification_cursor VALUES(?1,?2,?3)",
            params![account, epoch, before.unwrap_or(0).max(newest)],
        )?;
        let candidates = if let Some(before) = before.filter(|uid| *uid < newest) {
            let mut sql=tx.prepare("WITH RECURSIVE subscribed(node) AS (
                SELECT node FROM conversation_options WHERE account=?1 AND property='watched' AND enabled
                UNION SELECT e.child FROM conversation_edges e JOIN subscribed s ON e.parent=s.node WHERE e.account=?1
                UNION SELECT e.parent FROM conversation_edges e JOIN subscribed s ON e.child=s.node WHERE e.account=?1
              ) SELECT DISTINCT d.node FROM conversation_documents d JOIN conversation_arrivals k ON k.account=d.account AND k.node=d.node AND k.arrival=d.id
              JOIN imap_headers h ON (h.account,h.folder,h.uid_validity,h.uid)=(d.account,d.folder,d.epoch,d.uid)
              WHERE d.account=?1 AND d.folder='INBOX' AND d.epoch=?2 AND d.uid>?3 AND d.uid<=?4
              AND d.node IN (SELECT node FROM subscribed)
              AND NOT EXISTS (SELECT 1 FROM json_each(h.flags) WHERE lower(value)=?5) ORDER BY d.uid DESC")?;
            sql.query_map(params![account, epoch, before, newest, r"\seen"], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        tx.commit()?;
        let mut topics = Vec::new();
        let mut seen = HashSet::new();
        for node in candidates {
            if seen.contains(&node) {
                continue;
            }
            if let Some(thread) = self.conversation(account, &node, None, false)? {
                seen.extend(thread.rows.into_iter().map(|r| r.token));
                if thread.summary.watched && !thread.summary.muted {
                    topics.push(thread.summary.subject);
                }
            }
        }
        Ok(topics)
    }
}
