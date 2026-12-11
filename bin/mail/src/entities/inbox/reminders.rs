//! A reminder belongs to one IMAP delivery. A changed UID generation or an expunge
//! removes it in the same transaction as the header.
use super::{Store, conversation::Location, normalized_folder};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize, Serialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Kind {
    Later,
    FollowUp,
}
impl Kind {
    fn key(self) -> &'static str {
        match self {
            Self::Later => "later",
            Self::FollowUp => "follow-up",
        }
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct Reminder {
    pub folder: String,
    pub epoch: u32,
    pub uid: u32,
    pub original_folder: String,
    pub subject: String,
    pub due: i64,
    pub kind: Kind,
    pub notified: bool,
    pub clears_on_reply: bool,
    pub revision: String,
}

fn reminder(row: &rusqlite::Row<'_>) -> rusqlite::Result<Reminder> {
    Ok(Reminder {
        folder: row.get(0)?,
        epoch: row.get(1)?,
        uid: row.get(2)?,
        original_folder: row.get(3)?,
        subject: row.get(4)?,
        due: row.get(5)?,
        kind: if row.get::<_, String>(6)? == "later" {
            Kind::Later
        } else {
            Kind::FollowUp
        },
        notified: row.get(7)?,
        clears_on_reply: row.get(8)?,
        revision: row.get(9)?,
    })
}
const FIELDS: &str =
    "folder,epoch,uid,original_folder,subject,due,kind,notified,reply_to IS NOT NULL,revision";

impl Store {
    pub(crate) fn set_reminder(
        &mut self,
        account: &str,
        at: &Location,
        kind: Kind,
        due: i64,
        expected: Option<&str>,
    ) -> Result<String> {
        let folder = normalized_folder(account, &at.folder)?;
        self.prepare_conversations(account)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(expected) = expected {
            ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM mail_reminders WHERE account=? AND folder=? AND epoch=? AND uid=? AND revision=?)",
                params![account,folder,at.epoch,at.uid,expected], |r|r.get::<_,bool>(0))?,
                "This reminder was changed, moved or cleared. Reopen the reminder list");
        }
        let revision = Uuid::new_v4().to_string();
        // A prior reply, or an older UID discovered by paging backward, must not
        // clear a newly set follow-up. Capture both the index and inbox high-water marks.
        ensure!(tx.execute("INSERT INTO mail_reminders(account,folder,epoch,uid,original_folder,subject,due,kind,notified,reply_to,inbox_epoch,inbox_uid,after_document,revision)
            SELECT ?1,?2,?3,?4,?2,coalesce(d.subject,''),?5,?6,0,CASE WHEN ?6='follow-up' AND d.node LIKE 'id:%' THEN d.node END,
            (SELECT uid_validity FROM imap_folders WHERE account=?1 AND folder='INBOX'),
            coalesce((SELECT max(uid) FROM imap_headers WHERE account=?1 AND folder='INBOX'),0),
            coalesce((SELECT max(id) FROM conversation_documents WHERE account=?1),0),?7
            FROM conversation_documents d WHERE (d.account,d.folder,d.epoch,d.uid)=(?1,?2,?3,?4) AND ?5>unixepoch()
            ON CONFLICT(account,folder,epoch,uid) DO UPDATE SET subject=excluded.subject,due=excluded.due,kind=excluded.kind,notified=0,
            reply_to=excluded.reply_to,inbox_epoch=excluded.inbox_epoch,inbox_uid=excluded.inbox_uid,after_document=excluded.after_document,revision=excluded.revision",
            params![account,folder,at.epoch,at.uid,due,kind.key(),revision])?==1,"Select a cached message and a future time");
        tx.commit()?;
        Ok(revision)
    }
    pub(crate) fn reminders(&mut self, account: &str) -> Result<Vec<Reminder>> {
        self.clear_replied(account)?;
        let mut stmt = self.db.prepare(&format!(
            "SELECT {FIELDS} FROM mail_reminders WHERE account=?1 ORDER BY due,folder,uid"
        ))?;
        Ok(stmt
            .query_map([account], reminder)?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub(crate) fn dismiss_reminder(&self, account: &str, revision: &str) -> Result<()> {
        ensure!(
            self.db.execute(
                "DELETE FROM mail_reminders WHERE account=? AND revision=?",
                params![account, revision]
            )? == 1,
            "This reminder was changed or cleared. Reopen the reminder list"
        );
        Ok(())
    }
    /// Synchronize reply-based clearing without claiming any due notices.
    fn clear_replied(&mut self, account: &str) -> Result<()> {
        if self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM mail_reminders WHERE account=? AND reply_to IS NOT NULL)",
            [account],
            |r| r.get::<_, bool>(0),
        )? {
            self.prepare_conversations(account)?;
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute("UPDATE mail_reminders AS r SET inbox_epoch=f.uid_validity,
                inbox_uid=coalesce((SELECT max(uid) FROM imap_headers WHERE account=r.account AND folder='INBOX'),0)
                FROM imap_folders f WHERE r.account=? AND r.reply_to IS NOT NULL AND f.account=r.account AND f.folder='INBOX'
                AND r.inbox_epoch IS NOT NULL AND r.inbox_epoch<>f.uid_validity",[account])?;
            tx.execute("DELETE FROM mail_reminders AS r WHERE r.account=? AND r.reply_to IS NOT NULL AND EXISTS(
                SELECT 1 FROM conversation_edges e JOIN conversation_documents d ON d.id=e.document
                WHERE e.account=r.account AND e.parent=r.reply_to AND d.folder='INBOX' AND d.node<>r.reply_to AND d.id>r.after_document
                AND (r.inbox_epoch IS NULL OR (d.epoch=r.inbox_epoch AND d.uid>r.inbox_uid)))",[account])?;
            tx.commit()?;
        }
        Ok(())
    }

    pub(crate) fn service_reminders(
        &mut self,
        account: &str,
        now: i64,
    ) -> Result<(Vec<Reminder>, Option<i64>)> {
        self.clear_replied(account)?;
        if !self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM mail_reminders WHERE account=? AND notified=0 AND due<=?)",
            params![account, now],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok((Vec::new(), self.next_reminder(account)?));
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let sql = format!(
            "UPDATE mail_reminders SET notified=1 WHERE account=? AND notified=0 AND due<=? RETURNING {FIELDS}"
        );
        let due = tx
            .prepare(&sql)?
            .query_map(params![account, now], reminder)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let next = tx.query_row(
            "SELECT min(due) FROM mail_reminders WHERE account=? AND notified=0",
            [account],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok((due, next))
    }
    fn next_reminder(&self, account: &str) -> Result<Option<i64>> {
        Ok(self.db.query_row("SELECT due FROM mail_reminders WHERE account=? AND notified=0 ORDER BY due LIMIT 1",[account],|r|r.get(0)).optional()?)
    }
}

#[cfg(test)]
mod tests;
