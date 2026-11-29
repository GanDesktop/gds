//! Durable SMTP and IMAP boundaries. A per-item advisory lock spans the network
//! operation. Dropping a process releases it without guessing whether its peer committed.
use anyhow::{Result, bail, ensure};
use rusqlite::{Connection, Transaction, params};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Policy {
    Unconfigured,
    Server,
    Append,
}
impl Policy {
    fn name(self) -> &'static str {
        match self {
            Self::Unconfigured => "unconfigured",
            Self::Server => "server",
            Self::Append => "append",
        }
    }
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "unconfigured" | "" => Ok(Self::Unconfigured),
            "server" => Ok(Self::Server),
            "append" => Ok(Self::Append),
            _ => bail!("Sent-copy policy must be server or append"),
        }
    }
}
pub(crate) mod meetings;
mod receipts;
pub(crate) mod schedule;
pub(crate) use receipts::Decision;
pub struct Frozen {
    pub(crate) clouds: Vec<crate::entities::cloud::Seal>,
    pub subject: String,
    pub sender: String,
    pub recipients: Vec<String>,
    pub message_id: String,
    pub mime: Vec<u8>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Recipient {
    pub address: String,
    pub state: String,
    pub code: Option<i64>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Attempt {
    pub id: i64,
    pub started: i64,
    pub operation: String,
    pub result: String,
    pub detail: String,
    pub recipients: Vec<Recipient>,
    pub envelope: Vec<Recipient>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub restore_review: bool,
    pub(crate) schedule: Option<schedule::Plan>,
    pub id: Uuid,
    pub subject: String,
    pub message_id: String,
    pub source: Option<String>,
    pub created: i64,
    pub delivery: String,
    pub archive: String,
    pub policy: Policy,
    pub folder: Option<String>,
    pub detail: String,
    pub archive_detail: String,
    pub recipients: Vec<Recipient>,
}
#[derive(Debug)]
pub struct Payload {
    pub message_id: String,
    pub sender: String,
    pub recipients: Vec<String>,
    pub mime: Vec<u8>,
    pub archive_account: Option<String>,
}
pub struct Store {
    db: Connection,
    root: PathBuf,
    account: String,
}
pub struct Lease {
    id: Uuid,
    file: File,
}
impl Drop for Lease {
    fn drop(&mut self) {
        // A helper forked on another thread can retain the open file description
        // until exec. Release our flock as soon as this dispatch finishes.
        let _ = self.file.unlock();
    }
}
#[derive(Clone, Copy)]
pub enum Final {
    Accepted(i64),
    Rejected(i64),
    Deferred(i64),
    Unknown,
    NoRecipients,
}
impl Store {
    pub fn open(data: &Path, account: &str) -> Result<Self> {
        let root = data.join("outbox");
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&root)?;
        let path = root.join("queue.sqlite3");
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)?;
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "foreign_keys", true)?;
        db.execute_batch(include_str!("outbox/schema.sql"))?;
        Ok(Self {
            db,
            root,
            account: account.to_string(),
        })
    }

    /// Only confirmed delivery contributes a suggestion, including To, Cc and Bcc.
    pub(crate) fn recent_recipients(&self) -> Result<Vec<String>> {
        let mut query=self.db.prepare("SELECT r.address FROM recipients r JOIN messages m ON m.id=r.item
            WHERE m.account=? AND r.state IN ('accepted','observed')
            GROUP BY lower(r.address) ORDER BY max(coalesce((
                SELECT max(t.started) FROM attempts t WHERE t.item=m.id AND t.result IN ('accepted','observed')
            ),m.created)) DESC, lower(r.address) LIMIT 200")?;
        Ok(query
            .query_map([&self.account], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    #[cfg(test)]
    pub fn enqueue(
        &mut self,
        raw: Frozen,
        source: Option<&str>,
        archive_account: Option<&str>,
        policy: Policy,
        folder: Option<&str>,
    ) -> Result<Uuid> {
        self.enqueue_choice(
            raw,
            source,
            archive_account,
            policy,
            folder,
            schedule::Choice::Now,
        )
    }

    fn insert(
        tx: &Transaction<'_>,
        account: &str,
        raw: Frozen,
        source: Option<&str>,
        archive_account: Option<&str>,
        policy: Policy,
        folder: Option<&str>,
    ) -> Result<Uuid> {
        ensure!(
            !raw.recipients.is_empty() && !raw.mime.is_empty(),
            "Empty outgoing snapshot"
        );
        let id = Uuid::new_v4();
        let inserted=tx.execute("INSERT INTO messages(id,account,archive_account,source,subject,message_id,sender,mime,policy,folder) VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(account,source) DO NOTHING",
            params![id.to_string(),account,archive_account,source,raw.subject,raw.message_id,raw.sender,raw.mime,policy.name(),folder])?;
        if inserted == 0 {
            let found = tx.query_row(
                "SELECT id FROM messages WHERE account=? AND source=?",
                params![account, source],
                |r| r.get::<_, String>(0),
            )?;
            return Ok(Uuid::parse_str(&found)?);
        }
        if !raw.clouds.is_empty() {
            tx.execute(
                "INSERT INTO cloud_links VALUES(?,?)",
                params![id.to_string(), serde_json::to_string(&raw.clouds)?],
            )?;
        }
        for (index, addr) in raw.recipients.into_iter().enumerate() {
            tx.execute(
                "INSERT INTO recipients(item,seq,address) VALUES(?,?,?)",
                params![id.to_string(), i64::try_from(index)?, addr],
            )?;
        }
        Ok(id)
    }
    pub fn ids(&self) -> Result<Vec<Uuid>> {
        let mut stmt = self
            .db
            .prepare("SELECT id FROM messages WHERE account=? ORDER BY created DESC,rowid DESC")?;
        let ids = stmt
            .query_map([&self.account], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.into_iter().map(|s| Ok(Uuid::parse_str(&s)?)).collect()
    }
    pub fn item(&self, id: Uuid) -> Result<Item> {
        let raw=self.db.query_row("SELECT subject,message_id,source,created,delivery,archive,policy,folder,detail,archive_detail FROM messages WHERE id=? AND account=?",params![id.to_string(),self.account],|r|Ok((
            r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get::<_,String>(6)?,r.get(7)?,r.get(8)?,r.get(9)?)))?;
        let mut stmt = self
            .db
            .prepare("SELECT address,state,code FROM recipients WHERE item=? ORDER BY seq")?;
        let recipients = stmt
            .query_map([id.to_string()], |r| {
                Ok(Recipient {
                    address: r.get(0)?,
                    state: r.get(1)?,
                    code: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Item {
            restore_review: self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM restore_holds WHERE item=?)",
                [id.to_string()],
                |r| r.get(0),
            )?,
            schedule: self.plan(id)?,
            id,
            subject: raw.0,
            message_id: raw.1,
            source: raw.2,
            created: raw.3,
            delivery: raw.4,
            archive: raw.5,
            policy: Policy::parse(&raw.6)?,
            folder: raw.7,
            detail: raw.8,
            archive_detail: raw.9,
            recipients,
        })
    }
    pub fn attempts(&self, id: Uuid) -> Result<Vec<Attempt>> {
        self.item(id)?;
        let mut stmt = self.db.prepare(
            "SELECT id,started,operation,result,detail FROM attempts WHERE item=? ORDER BY id DESC",
        )?;
        let mut attempts = stmt
            .query_map([id.to_string()], |r| {
                Ok(Attempt {
                    id: r.get(0)?,
                    started: r.get(1)?,
                    operation: r.get(2)?,
                    result: r.get(3)?,
                    detail: r.get(4)?,
                    recipients: vec![],
                    envelope: vec![],
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut recips = self.db.prepare(
            "SELECT address,state,code FROM attempt_recipients WHERE attempt=? ORDER BY rowid",
        )?;
        let mut envelopes = self.db.prepare(
            "SELECT address,state,code FROM envelope_replies WHERE attempt=? ORDER BY rowid",
        )?;
        for a in &mut attempts {
            for (out, stmt) in [
                (&mut a.recipients, &mut recips),
                (&mut a.envelope, &mut envelopes),
            ] {
                *out = stmt
                    .query_map([a.id], |r| {
                        Ok(Recipient {
                            address: r.get(0)?,
                            state: r.get(1)?,
                            code: r.get(2)?,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
            }
        }
        Ok(attempts)
    }
    pub(crate) fn reviewed(&self, id: Uuid) -> Result<Item> {
        ensure!(
            self.item(id)?.restore_review,
            "This message is not waiting for restore review"
        );
        self.db
            .execute("DELETE FROM restore_holds WHERE item=?", [id.to_string()])?;
        self.item(id)
    }
    pub fn acquire(&mut self, id: Uuid) -> Result<Option<Lease>> {
        ensure!(
            !self.item(id)?.restore_review,
            "This restored message is paused. Review the recipients, delivery history and Sent mailbox before releasing it."
        );
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.root.join(format!("{id}.lock")))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let lease = Lease { id, file };
        self.recover(&lease)?;
        Ok(Some(lease))
    }
    fn recover(&mut self, lease: &Lease) -> Result<()> {
        let row = self.item(lease.id)?;
        let key = lease.id.to_string();
        let tx = self.db.transaction()?;
        if row.delivery == "submitting" || row.delivery == "awaiting" {
            let after_data = row.delivery == "awaiting";
            let next = if after_data { "unknown" } else { "queued" };
            tx.execute(
                "UPDATE recipients SET state=? WHERE item=? AND state='ready'",
                params![next, key],
            )?;
            finish_open(
                &tx,
                &key,
                "smtp",
                next,
                "Process stopped before the final response was recorded",
            )?;
            summarize(&tx, &key, "Interrupted submission")?;
        }
        if row.archive == "appending" {
            tx.execute("UPDATE messages SET archive='unknown',archive_detail='APPEND confirmation missing' WHERE id=?",[&key])?;
            finish_open(
                &tx,
                &key,
                "archive",
                "unknown",
                "APPEND confirmation missing",
            )?;
        } else {
            finish_open(
                &tx,
                &key,
                "archive",
                "interrupted",
                "Interrupted before APPEND",
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn cloud_links(&self, id: Uuid) -> Result<Vec<crate::entities::cloud::Seal>> {
        use rusqlite::OptionalExtension;
        let json:Option<String>=self.db.query_row("SELECT c.seals FROM cloud_links c JOIN messages m ON m.id=c.item WHERE c.item=? AND m.account=?",params![id.to_string(),self.account],|r|r.get(0)).optional()?;
        Ok(json
            .map(|v| serde_json::from_str(&v))
            .transpose()?
            .unwrap_or_default())
    }
    pub fn payload(&self, id: Uuid) -> Result<Payload> {
        let item = self.item(id)?;
        let (sender, mime, archive_account) = self.db.query_row(
            "SELECT sender,mime,archive_account FROM messages WHERE id=?",
            [id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        Ok(Payload {
            message_id: item.message_id,
            sender,
            mime,
            archive_account,
            recipients: item
                .recipients
                .into_iter()
                .filter(|r| r.state == "queued")
                .map(|r| r.address)
                .collect(),
        })
    }
    pub fn retry_recipients(&mut self, lease: &Lease, include_rejections: bool) -> Result<()> {
        let item = self.item(lease.id)?;
        ensure!(item.delivery != "unknown", "Check uncertain delivery first");
        let key = lease.id.to_string();
        let tx = self.db.transaction()?;
        let changed=tx.execute("UPDATE recipients SET state='queued',code=NULL WHERE item=? AND (state='deferred' OR (? AND state='rejected'))",params![key,include_rejections])?;
        ensure!(
            changed > 0 || item.delivery == "queued",
            "No recipients to retry"
        );
        summarize(&tx, &key, "Retry requested for undelivered recipients")?;
        tx.commit()?;
        Ok(())
    }
    pub fn begin_smtp(&mut self, lease: &Lease) -> Result<i64> {
        let key = lease.id.to_string();
        let tx = self.db.transaction()?;
        ensure!(
            tx.execute(
                "UPDATE messages SET delivery='submitting' WHERE id=? AND delivery='queued'",
                [&key]
            )? == 1,
            "This message is not queued"
        );
        tx.execute(
            "INSERT INTO attempts(item,operation,result) VALUES(?,'smtp','running')",
            [&key],
        )?;
        let attempt = tx.last_insert_rowid();
        tx.execute("INSERT INTO attempt_recipients(attempt,address,state) SELECT ?,address,'queued' FROM recipients WHERE item=? AND state='queued' ORDER BY seq",params![attempt,key])?;
        tx.commit()?;
        Ok(attempt)
    }

    /// This commit must precede the worker's permission to write any DATA bytes.
    pub fn envelope(
        &mut self,
        lease: &Lease,
        attempt: i64,
        will_send: bool,
        recipients: &[Recipient],
    ) -> Result<()> {
        let key = lease.id.to_string();
        let tx = self.db.transaction()?;
        for r in recipients {
            ensure!(
                matches!(r.state.as_str(), "ready" | "deferred" | "rejected"),
                "Invalid SMTP envelope outcome"
            );
            tx.execute(
                "INSERT INTO envelope_replies(attempt,address,state,code) VALUES(?,?,?,?)",
                params![attempt, r.address, r.state, r.code],
            )?;
            ensure!(tx.execute("UPDATE attempt_recipients SET state=?,code=? WHERE attempt=? AND address=? AND state='queued'",params![r.state,r.code,attempt,r.address])?==1,"Unexpected SMTP recipient");
            tx.execute(
                "UPDATE recipients SET state=?,code=? WHERE item=? AND address=?",
                params![r.state, r.code, key, r.address],
            )?;
        }
        ensure!(
            tx.query_row(
                "SELECT count(*) FROM attempt_recipients WHERE attempt=? AND state='queued'",
                [attempt],
                |r| r.get::<_, i64>(0)
            )? == 0,
            "Incomplete SMTP envelope"
        );
        if will_send {
            ensure!(
                recipients.iter().any(|r| r.state == "ready"),
                "No recipients accepted at RCPT"
            );
            tx.execute("UPDATE messages SET delivery='awaiting' WHERE id=?", [&key])?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn end_smtp(
        &mut self,
        lease: &Lease,
        attempt: i64,
        outcome: Final,
        reason: &str,
    ) -> Result<()> {
        let (state, code) = match outcome {
            Final::Accepted(c) => ("accepted", Some(c)),
            Final::Rejected(c) => ("rejected", Some(c)),
            Final::Deferred(c) => ("deferred", Some(c)),
            Final::Unknown => ("unknown", None),
            Final::NoRecipients => ("no_recipients", None),
        };
        let key = lease.id.to_string();
        let tx = self.db.transaction()?;
        tx.execute("UPDATE recipients SET state=?,code=? WHERE item=? AND address IN (SELECT address FROM attempt_recipients WHERE attempt=? AND state IN ('ready','queued'))",params![state,code,key,attempt])?;
        tx.execute("UPDATE attempt_recipients SET state=?,code=? WHERE attempt=? AND state IN ('ready','queued')",params![state,code,attempt])?;
        tx.execute(
            "UPDATE attempts SET result=?,detail=? WHERE id=?",
            params![state, reason, attempt],
        )?;
        summarize(&tx, &key, reason)?;
        tx.commit()?;
        Ok(())
    }
    pub fn postpone(&mut self, lease: &Lease, attempt: i64, reason: &str) -> Result<()> {
        let key = lease.id.to_string();
        let tx = self.db.transaction()?;
        tx.execute(
            "UPDATE attempts SET result='deferred',detail=? WHERE id=?",
            params![reason, attempt],
        )?;
        summarize(&tx, &key, reason)?;
        tx.commit()?;
        Ok(())
    }
    pub fn set_policy(
        &mut self,
        lease: &Lease,
        policy: Policy,
        folder: Option<&str>,
        account: Option<&str>,
    ) -> Result<()> {
        ensure!(policy != Policy::Unconfigured, "Choose a sent-copy policy");
        let changed=self.db.execute("UPDATE messages SET policy=?,folder=?,archive_account=coalesce(archive_account,?) WHERE id=? AND policy='unconfigured' AND archive NOT IN ('complete','appending','unknown')",params![policy.name(),folder,account,lease.id.to_string()])?;
        ensure!(changed == 1, "This message already has a sent-copy policy");
        Ok(())
    }
    pub fn begin_archive(&mut self, lease: &Lease) -> Result<i64> {
        self.db.execute(
            "INSERT INTO attempts(item,operation,result) VALUES(?,'archive','running')",
            [lease.id.to_string()],
        )?;
        Ok(self.db.last_insert_rowid())
    }
    pub fn allow_append(&mut self, lease: &Lease, folder: &str) -> Result<()> {
        ensure!(self.db.execute("UPDATE messages SET archive='appending',folder=? WHERE id=? AND policy='append' AND archive='pending'",params![folder,lease.id.to_string()])?==1,"APPEND is not authorized for this queue state");
        Ok(())
    }
    pub fn archive_result(
        &mut self,
        lease: &Lease,
        attempt: i64,
        status: &str,
        folder: Option<&str>,
        reason: &str,
    ) -> Result<()> {
        ensure!(
            matches!(status, "pending" | "complete" | "unknown" | "waiting"),
            "Invalid archive result"
        );
        let key = lease.id.to_string();
        let tx = self.db.transaction()?;
        tx.execute(
            "UPDATE messages SET archive=?,folder=coalesce(?,folder),archive_detail=? WHERE id=?",
            params![status, folder, reason, key],
        )?;
        tx.execute(
            "UPDATE attempts SET result=?,detail=? WHERE id=?",
            params![status, reason, attempt],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn mark_observed(&mut self, lease: &Lease, reason: &str) -> Result<()> {
        let key = lease.id.to_string();
        let tx = self.db.transaction()?;
        tx.execute(
            "UPDATE recipients SET state='observed' WHERE item=? AND state='unknown'",
            [&key],
        )?;
        tx.execute(
            "INSERT INTO attempts(item,operation,result,detail) VALUES(?,'reconcile','observed',?)",
            params![key, reason],
        )?;
        summarize(&tx, &key, reason)?;
        tx.commit()?;
        Ok(())
    }
}

fn finish_open(tx: &Transaction<'_>, id: &str, op: &str, state: &str, note: &str) -> Result<()> {
    tx.execute("UPDATE attempt_recipients SET state=? WHERE state='ready' AND attempt IN (SELECT id FROM attempts WHERE item=? AND operation=? AND result='running')",params![state,id,op])?;
    tx.execute(
        "UPDATE attempts SET result=?,detail=? WHERE item=? AND operation=? AND result='running'",
        params![state, note, id, op],
    )?;
    Ok(())
}
fn summarize(tx: &Transaction<'_>, id: &str, detail: &str) -> Result<()> {
    let mut stmt = tx.prepare("SELECT state FROM recipients WHERE item=?")?;
    let states = stmt
        .query_map([id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let accepted = states
        .iter()
        .filter(|s| matches!(s.as_str(), "accepted" | "observed"))
        .count();
    let delivery = if states.iter().any(|s| s == "unknown") {
        "unknown"
    } else if states.iter().any(|s| s == "queued") {
        "queued"
    } else if accepted == states.len() && states.iter().any(|state| state == "observed") {
        "observed"
    } else if accepted == states.len() {
        "accepted"
    } else if accepted > 0 {
        "partial"
    } else if states.iter().any(|s| s == "deferred") {
        "deferred"
    } else {
        "rejected"
    };
    tx.execute("UPDATE messages SET delivery=?,detail=?,archive=CASE WHEN ?>0 AND archive='waiting' THEN 'pending' ELSE archive END WHERE id=?",params![delivery,detail,i64::try_from(accepted)?,id])?;
    Ok(())
}

#[cfg(test)]
mod tests;
