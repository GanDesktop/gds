//! Offline intents retain their exact source identity even after its cached header expires.
use super::{
    Store,
    labels::{self, Scope},
    normalized_folder,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

mod commit;
pub(crate) use commit::Renamed;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Action {
    Seen(bool),
    Star(bool),
    Move(String),
    Copy(String),
    GmailArchive(String),
    Trash(String),
    Restore,
    Purge,
    EmptyTrash,
    Label(Scope, String, bool),
}
impl Action {
    fn columns(&self) -> (&'static str, Option<bool>, Option<&str>) {
        match self {
            Self::Label(scope, name, apply) => (
                match scope {
                    Scope::Local => "local-label",
                    Scope::Keyword => "keyword",
                    Scope::Gmail => "gmail-label",
                },
                Some(*apply),
                Some(name),
            ),
            Self::Seen(v) => ("seen", Some(*v), None),
            Self::Star(v) => ("star", Some(*v), None),
            Self::Move(s) => ("move", None, Some(s)),
            Self::GmailArchive(s) => ("gmail-archive", None, Some(s)),
            Self::Copy(s) => ("copy", None, Some(s)),
            Self::Trash(s) => ("trash", None, Some(s)),
            Self::Restore => ("restore", None, None),
            Self::EmptyTrash => ("empty-trash", None, None),
            Self::Purge => ("purge", None, None),
        }
    }
    pub(crate) fn kind(&self) -> &'static str {
        self.columns().0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum State {
    Pending,
    Applied,
    Failed,
    Conflict,
    Uncertain,
}
impl State {
    fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Applied => "applied",
            Self::Failed => "failed",
            Self::Conflict => "conflict",
            Self::Uncertain => "uncertain",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Entry {
    pub id: i64,
    pub folder: String,
    pub epoch: u32,
    pub uid: u32,
    pub action: Action,
    pub state: State,
    pub reviewed: bool,
    pub detail: String,
    pub target: Option<String>,
    pub target_epoch: Option<u32>,
    pub target_uid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gmail_msgid: Option<String>,
    #[serde(skip)]
    pub gmail_verify_only: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Outcome {
    pub state: State,
    #[serde(default)]
    pub detail: String,
    pub flags: Option<Vec<String>>,
    pub target_epoch: Option<u32>,
    pub target_uid: Option<u32>,
    pub target_count: Option<u32>,
    #[serde(default)]
    pub local_only: bool,
    pub gmail: Option<labels::Gmail>,
    #[serde(default)]
    pub gmail_verify_only: bool,
}

const COLUMNS: &str = "SELECT id,folder,epoch,uid,kind,desired,target,target_epoch,target_uid,state,detail,gmail_msgid,gmail_verify_only FROM imap_actions";

fn decode(row: &Row<'_>) -> rusqlite::Result<Entry> {
    let kind: String = row.get(4)?;
    let target: Option<String> = row.get(6)?;
    let action = match kind.as_str() {
        "local-label" => Action::Label(Scope::Local, row.get(6)?, row.get(5)?),
        "keyword" => Action::Label(Scope::Keyword, row.get(6)?, row.get(5)?),
        "gmail-label" => Action::Label(Scope::Gmail, row.get(6)?, row.get(5)?),
        "seen" => Action::Seen(row.get(5)?),
        "star" => Action::Star(row.get(5)?),
        "move" => Action::Move(row.get(6)?),
        "gmail-archive" => Action::GmailArchive(row.get(6)?),
        "copy" => Action::Copy(row.get(6)?),
        "trash" => Action::Trash(row.get(6)?),
        "restore" => Action::Restore,
        "purge" => Action::Purge,
        "empty-trash" => Action::EmptyTrash,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    let saved_state: String = row.get(9)?;
    let state = match saved_state.as_str() {
        "pending" | "dispatching" => State::Pending,
        "applied" => State::Applied,
        "conflict" => State::Conflict,
        "failed" => State::Failed,
        "uncertain" | "reviewed" => State::Uncertain,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(Entry {
        id: row.get(0)?,
        folder: row.get(1)?,
        epoch: row.get(2)?,
        uid: row.get(3)?,
        action,
        state,
        reviewed: saved_state == "reviewed",
        detail: row.get(10)?,
        target,
        target_epoch: row.get(7)?,
        target_uid: row.get(8)?,
        gmail_msgid: row.get(11)?,
        gmail_verify_only: row.get(12)?,
    })
}

impl Store {
    pub(crate) fn pending_actions(&self, account: &str) -> Result<Vec<Entry>> {
        let mut q = self.db.prepare(&format!(
            "{COLUMNS} WHERE account=?1 AND state='pending' ORDER BY id"
        ))?;
        Ok(q.query_map([account], decode)?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub(crate) fn cached_names(&self, account: &str) -> Result<Vec<String>> {
        let mut q = self
            .db
            .prepare("SELECT folder FROM imap_folders WHERE account=?1
            UNION SELECT target FROM imap_actions WHERE account=?1 AND kind IN ('copy','move','trash','restore') AND target IS NOT NULL AND state IN ('pending','failed')")?;
        Ok(q.query_map([account], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub(crate) fn last_trash(
        &self,
        account: &str,
        folder: &str,
        epoch: u32,
        uid: u32,
        target: &str,
    ) -> Result<Option<Entry>> {
        let sql = format!(
            "{COLUMNS} WHERE account=? AND folder=? AND epoch=? AND uid=? AND kind='trash' AND target=? ORDER BY id DESC LIMIT 1"
        );
        Ok(self
            .db
            .query_row(&sql, params![account, folder, epoch, uid, target], decode)
            .optional()?)
    }
    pub(crate) fn actions(&self, account: &str) -> Result<Vec<Entry>> {
        let mut q = self
            .db
            .prepare(&format!("{COLUMNS} WHERE account=?1 ORDER BY id"))?;
        Ok(q.query_map([account], decode)?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub(crate) fn action(&self, account: &str, id: i64) -> Result<Entry> {
        Ok(self.db.query_row(
            &format!("{COLUMNS} WHERE account=?1 AND id=?2"),
            params![account, id],
            decode,
        )?)
    }
    pub(crate) fn enqueue(
        &mut self,
        account: &str,
        folder: &str,
        epoch: u32,
        uids: &[u32],
        action: &Action,
    ) -> Result<Vec<Entry>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids = Self::enqueue_tx(&tx, account, folder, epoch, uids, action)?;
        tx.commit()?;
        ids.into_iter().map(|id| self.action(account, id)).collect()
    }

    pub(super) fn enqueue_tx(
        tx: &rusqlite::Transaction<'_>,
        account: &str,
        folder: &str,
        epoch: u32,
        uids: &[u32],
        action: &Action,
    ) -> Result<Vec<i64>> {
        let folder = normalized_folder(account, folder)?;
        ensure!(
            epoch != 0 && !uids.is_empty() && !uids.contains(&0),
            "Select messages with stable UIDs"
        );
        let (kind, desired, explicit) = action.columns();
        if let Action::Label(scope, name, _) = action {
            ensure!(scope.name(name)? == *name, "Invalid label name");
        } else if let Some(name) = explicit {
            ensure!(
                !name.trim().is_empty()
                    && !name.chars().any(char::is_control)
                    && (matches!(action, Action::GmailArchive(_))
                        || normalized_folder(account, name)? != folder),
                "Select a different destination folder"
            );
        }
        let mut unique = HashSet::new();
        let mut ids = Vec::new();
        for &uid in uids.iter().filter(|uid| unique.insert(**uid)) {
            let known:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM imap_headers WHERE account=? AND folder=? AND uid_validity=? AND uid=?)",
                params![account,folder,epoch,uid], |r|r.get(0))?;
            let mut problem = None;
            if !known && !matches!(action, Action::Purge | Action::EmptyTrash) {
                problem = Some("The selected message or folder generation has changed");
            }
            let gmail_msgid: Option<String> = if matches!(action, Action::GmailArchive(_)) {
                let id = tx.query_row("SELECT g.msgid FROM imap_memberships m JOIN gmail_letters g USING(account,local_id)
                    WHERE m.account=? AND m.folder=? AND m.uid_validity=? AND m.uid=?",params![account,folder,epoch,uid],|r|r.get(0)).optional()?;
                if id.is_none() {
                    problem =
                        Some("Refresh the source folder to obtain its Gmail message identity");
                }
                id
            } else {
                None
            };
            let mut target = if matches!(action, Action::Label(..)) {
                explicit.map(str::to_owned)
            } else {
                explicit
                    .map(|name| normalized_folder(account, name).map(str::to_owned))
                    .transpose()?
            };
            let mut target_epoch: Option<u32> = None;
            if matches!(action, Action::Restore) {
                let origin=tx.query_row("SELECT folder,epoch FROM imap_actions WHERE kind='trash' AND state='applied'
                    AND account=? AND target=? AND target_epoch=? AND target_uid=? ORDER BY id DESC LIMIT 1",
                    params![account,folder,epoch,uid],|r| Ok((r.get(0)?,r.get(1)?))).optional()?;
                if let Some((name, validity)) = origin {
                    target = Some(name);
                    target_epoch = Some(validity);
                } else {
                    problem = Some("There is no confirmed original folder for this message");
                }
            } else if !matches!(action, Action::Label(..))
                && let Some(name) = &target
            {
                target_epoch = tx
                    .query_row(
                        "SELECT uid_validity FROM imap_folders WHERE account=? AND folder=?",
                        params![account, name],
                        |r| r.get(0),
                    )
                    .optional()?;
            }
            let duplicate=tx.query_row(
                "SELECT CASE WHEN kind=?5 AND desired IS ?6 AND target IS ?7 AND state='pending' THEN id END
                 FROM imap_actions WHERE account=?1 AND folder=?2 AND epoch=?3 AND uid=?4 ORDER BY id DESC LIMIT 1",
                params![account,folder,epoch,uid,kind,desired,target],|r|r.get::<_,Option<i64>>(0)
            ).optional()?.flatten();
            if let Some(id) = duplicate {
                ids.push(id);
                continue;
            }
            let local_only=if let Action::Label(scope,name,apply)=action && problem.is_none() && labels::local_only(tx,account,folder,epoch,*scope,name)?
                && !tx.query_row("SELECT EXISTS(SELECT 1 FROM imap_actions WHERE account=? AND folder=? AND epoch=? AND uid=?
                    AND kind=? AND target=? AND state IN ('pending','dispatching'))",params![account,folder,epoch,uid,kind,name],|r|r.get::<_,bool>(0))? {
                labels::local(tx,account,folder,epoch,uid,name,*apply)?;
                if *scope!=Scope::Local {
                    labels::fallback_color(tx,account,*scope,name)?;
                    problem=Some("Saved on this device. This mailbox does not support the requested label.");
                }
                true
            } else {false};
            let state = if local_only {
                "applied"
            } else if problem.is_some() {
                "conflict"
            } else {
                "pending"
            };
            tx.execute("INSERT INTO imap_actions(account,folder,epoch,uid,kind,desired,target,target_epoch,state,detail,gmail_msgid) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                params![account,folder,epoch,uid,kind,desired,target,target_epoch,state,problem.unwrap_or(""),gmail_msgid])?;
            ids.push(tx.last_insert_rowid());
        }
        Ok(ids)
    }

    /// The account-wide file lock guarantees that a dispatch left behind here belongs
    /// to a dead process. Only setting an individual persistent flag is safely repeatable.
    pub(crate) fn recover_actions(&self, account: &str) -> Result<()> {
        self.db.execute("UPDATE imap_actions SET state=CASE WHEN kind IN ('seen','star','keyword','gmail-label','gmail-archive') THEN 'pending' ELSE 'uncertain' END,
            detail='Connection ended before the server acknowledgement was saved' WHERE account=? AND state='dispatching'",[account])?;
        Ok(())
    }
    pub(crate) fn begin_action(&self, account: &str, id: i64) -> Result<bool> {
        Ok(self.db.execute("UPDATE imap_actions AS a SET state='dispatching',detail='',gmail_verify_only=(kind='gmail-archive') WHERE account=?1 AND id=?2 AND state='pending'
            AND NOT EXISTS(SELECT 1 FROM imap_actions p WHERE (p.account,p.folder,p.epoch,p.uid)=(a.account,a.folder,a.epoch,a.uid)
              AND p.id<a.id AND p.state IN ('pending','dispatching','uncertain'))",params![account,id])?==1)
    }
    pub(crate) fn acknowledge_action(&self, account: &str, id: i64) -> Result<Entry> {
        ensure!(self.db.execute("UPDATE imap_actions SET state='reviewed',detail='Reviewed manually. This action will not be resent.'
            WHERE account=?1 AND id=?2 AND state='uncertain'",params![account,id])?==1,"Only an unreviewed, uncertain result can be acknowledged");
        self.action(account, id)
    }
    pub(crate) fn retry_action(&self, account: &str, id: i64) -> Result<()> {
        let entry = self.action(account, id)?;
        ensure!(
            matches!(entry.state, State::Failed | State::Pending),
            "Replay requires a pending action or an explicit server refusal"
        );
        self.db.execute(
            "UPDATE imap_actions SET state='pending',detail='' WHERE id=? AND account=?",
            params![id, account],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
