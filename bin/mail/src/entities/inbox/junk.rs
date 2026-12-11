//! Per-account learning and reversible quarantine. Every move retains the normal IMAP
//! journal's source epoch and retry semantics. Automatic decisions never train the model.
mod model;
#[cfg(test)]
mod tests;
use super::{
    Store,
    actions::{Action, Entry},
};
use anyhow::{Context, Result, ensure};
use model::Sample;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum Verdict {
    Junk,
    Good,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Held {
    pub id: i64,
    pub subject: String,
    pub origin: String,
    pub automatic: bool,
    pub saved: bool,
    pub expires: i64,
    pub state: String,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Status {
    pub enabled: bool,
    pub junk: u32,
    pub good: u32,
    pub allow: Vec<String>,
    pub held: Vec<Held>,
}

pub(super) fn incoming(
    tx: &Transaction<'_>,
    account: &str,
    epoch: u32,
    after: u32,
    uids: &[u32],
) -> Result<()> {
    if !enabled(tx, account)? {
        return Ok(());
    }
    let mut add = tx.prepare_cached(
        "INSERT OR IGNORE INTO mail_junk_arrivals SELECT account,folder,uid_validity,uid
              FROM imap_headers WHERE account=? AND folder='INBOX'
              AND uid_validity=? AND uid=?",
    )?;
    for uid in uids.iter().filter(|uid| **uid > after) {
        add.execute(params![account, epoch, uid])?;
    }
    Ok(())
}
fn enabled(db: &Connection, account: &str) -> Result<bool> {
    Ok(db
        .query_row(
            "SELECT enabled FROM mail_junk_settings WHERE account=?",
            [account],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false))
}
fn expire(db: &Connection, account: &str) -> Result<()> {
    db.execute(
        "UPDATE mail_junk_quarantine SET original=NULL
              WHERE account=? AND original IS NOT NULL AND expires<=unixepoch()",
        [account],
    )?;
    Ok(())
}
fn isolate(
    tx: &Transaction<'_>,
    account: &str,
    sample: &Sample,
    dest: &str,
    automatic: bool,
) -> Result<i64> {
    let (folder, epoch, uid) = (&sample.folder, sample.epoch, sample.uid);
    ensure!(
        dest != folder && !dest.eq_ignore_ascii_case("INBOX"),
        "Select a separate Junk folder"
    );
    if let Some(id)=tx.query_row("SELECT x.id FROM imap_actions x JOIN mail_junk_quarantine q
              ON q.action_id=x.id WHERE x.account=? AND x.folder=?
              AND x.epoch=? AND x.uid=? AND x.target=? AND x.state IN ('pending','dispatching','uncertain','failed')
              ORDER BY x.id DESC LIMIT 1",params![account,folder,epoch,uid,dest],|row|row.get(0)).optional()? {
        if !automatic {
            tx.execute("UPDATE mail_junk_quarantine SET automatic=0 WHERE action_id=?",[id])?;
        }
        return Ok(id);
    }
    let id = Store::enqueue_tx(
        tx,
        account,
        folder,
        epoch,
        &[uid],
        &Action::Move(dest.to_owned()),
    )?[0];
    tx.execute("INSERT OR IGNORE INTO mail_junk_quarantine(action_id,account,local_id,subject,automatic,original) VALUES(?1,?2,?3,?4,?5,(SELECT raw
              FROM imap_messages WHERE account=?2 AND folder=?6
              AND uid_validity=?7 AND uid=?8))",params![id,account,sample.id,sample.subject,automatic,folder,epoch,uid])?;
    Ok(id)
}
impl Store {
    pub(crate) fn expire_junk_copies(&self, account: &str) -> Result<()> {
        expire(&self.db, account)
    }
    pub(crate) fn junk_status(&self, account: &str) -> Result<Status> {
        expire(&self.db, account)?;
        let mut query = self
            .db
            .prepare("SELECT address FROM mail_junk_allow WHERE account=? ORDER BY address")?;
        let allow = query
            .query_map([account], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let (junk, good) = self.db.query_row(
            "SELECT count(*) FILTER(WHERE verdict=1),count(*) FILTER(WHERE verdict=-1)
              FROM mail_junk_training WHERE account=?",
            [account],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut query = self.db.prepare(
            "SELECT action_id,subject,folder,automatic,original IS NOT NULL,expires,state
              FROM mail_junk_quarantine q JOIN imap_actions x
              ON x.id=q.action_id AND x.account=q.account WHERE q.account=?
              AND expires>unixepoch() ORDER BY action_id DESC",
        )?;
        let held = query
            .query_map([account], |row| {
                Ok(Held {
                    id: row.get(0)?,
                    subject: row.get(1)?,
                    origin: row.get(2)?,
                    automatic: row.get(3)?,
                    saved: row.get(4)?,
                    expires: row.get(5)?,
                    state: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Status {
            enabled: enabled(&self.db, account)?,
            allow,
            junk,
            good,
            held,
        })
    }
    pub(crate) fn junk_enable(&mut self, account: &str, on: bool) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO mail_junk_settings VALUES(?,?) ON CONFLICT(account) DO UPDATE
              SET enabled=excluded.enabled",
            params![account, on],
        )?;
        if !on {
            tx.execute("DELETE FROM mail_junk_arrivals WHERE account=?", [account])?;
        }
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn junk_trust(&self, account: &str, value: &str, on: bool) -> Result<()> {
        let addr = model::address(value)?;
        self.db.execute(
            if on {
                "INSERT OR IGNORE INTO mail_junk_allow VALUES(?,?)"
            } else {
                "DELETE FROM mail_junk_allow WHERE account=? AND address=?"
            },
            params![account, addr],
        )?;
        Ok(())
    }
    pub(crate) fn junk_mark(
        &mut self,
        account: &str,
        folder: &str,
        epoch: u32,
        uids: &[u32],
        verdict: Verdict,
        junk: Option<&str>,
    ) -> Result<Vec<Entry>> {
        ensure!(!uids.is_empty(), "Select a message");
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ids = Vec::new();
        for &uid in uids {
            let sample = Sample::load(&tx, account, folder, epoch, uid)?
                .context("Message has left the selected folder or changed generation")?;
            match verdict {
                Verdict::Junk => {
                    let dest = junk.context("Choose a Junk folder in folder management")?;
                    sample.teach(&tx, account, 1)?;
                    if folder != dest {
                        ids.push(isolate(&tx, account, &sample, dest, false)?);
                    }
                }
                Verdict::Good => {
                    sample.teach(&tx, account, -1)?;
                    tx.execute("UPDATE imap_actions SET state='conflict',detail='Cancelled by manual Not junk correction'
              WHERE account=?1 AND folder=?2 AND epoch=?3 AND uid=?4
              AND state IN ('pending','failed') AND id IN (SELECT action_id
              FROM mail_junk_quarantine WHERE account=?1 AND local_id=?5)",params![account,folder,epoch,uid,sample.id])?;
                    let origin:Option<(String,u32)>=tx.query_row("SELECT x.folder,x.epoch FROM imap_actions x JOIN mail_junk_quarantine q
              ON q.action_id=x.id WHERE x.account=? AND x.target=?
              AND x.target_epoch=? AND x.target_uid=? AND x.state='applied'
              ORDER BY id DESC LIMIT 1",params![account,folder,epoch,uid],|row|Ok((row.get(0)?,row.get(1)?))).optional()?;
                    if origin.is_some() || junk == Some(folder) {
                        let (dest, origin_epoch) = origin
                            .map_or(("INBOX".to_owned(), None), |(destination, epoch)| {
                                (destination, Some(epoch))
                            });
                        let id = Self::enqueue_tx(
                            &tx,
                            account,
                            folder,
                            epoch,
                            &[uid],
                            &Action::Move(dest),
                        )?[0];
                        if let Some(original_epoch) = origin_epoch {
                            tx.execute("UPDATE imap_actions SET target_epoch=? WHERE id=? AND account=? AND state='pending'",params![original_epoch,id,account])?;
                        }
                        ids.push(id);
                    }
                }
            }
        }
        tx.commit()?;
        ids.into_iter().map(|id| self.action(account, id)).collect()
    }
    pub(crate) fn junk_arrivals(&mut self, account: &str, dest: Option<&str>) -> Result<()> {
        let Some(dest) = dest else { return Ok(()) };
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut query = tx.prepare(
            "SELECT epoch,uid FROM mail_junk_arrivals WHERE account=? ORDER BY epoch,uid",
        )?;
        let candidates = query
            .query_map([account], |row| {
                Ok((row.get::<_, u32>(0)?, row.get::<_, u32>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(query);
        for (epoch, uid) in candidates {
            let moving:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM imap_actions WHERE account=?
              AND folder='INBOX' AND epoch=? AND uid=? AND kind IN('move','trash','purge','empty-trash')
              AND state IN('pending','dispatching','uncertain'))",params![account,epoch,uid],|row|row.get(0))?;
            if !moving
                && let Some(sample) = Sample::load(&tx, account, "INBOX", epoch, uid)?
                && sample.spam(&tx, account)?
            {
                isolate(&tx, account, &sample, dest, true)?;
            }
            tx.execute(
                "DELETE FROM mail_junk_arrivals WHERE account=? AND epoch=? AND uid=?",
                params![account, epoch, uid],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn junk_has_arrivals(&self, account: &str) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM mail_junk_arrivals WHERE account=?)",
            [account],
            |row| row.get(0),
        )?)
    }
    pub(crate) fn junk_has_moves(&self, account: &str) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM imap_actions x JOIN mail_junk_quarantine q
              ON q.action_id=x.id WHERE x.account=? AND x.state='pending')",
            [account],
            |row| row.get(0),
        )?)
    }
    pub(crate) fn junk_needs_original(&self, account: &str, id: i64) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM mail_junk_quarantine
              WHERE account=? AND action_id=? AND (original IS NULL OR expires<=unixepoch()))",
            params![account, id],
            |row| row.get(0),
        )?)
    }
    pub(crate) fn junk_may_move(
        &self,
        account: &str,
        entry: &Entry,
        destination: impl FnOnce() -> Result<Option<String>>,
    ) -> Result<bool> {
        let auto:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM mail_junk_quarantine WHERE account=? AND action_id=? AND automatic)",params![account,entry.id],|row|row.get(0))?;
        if !auto {
            return Ok(true);
        }
        if enabled(&self.db, account)?
            && entry.target == destination()?
            && let Some(sample) =
                Sample::load(&self.db, account, &entry.folder, entry.epoch, entry.uid)?
            && sample.spam(&self.db, account)?
        {
            return Ok(true);
        }
        self.db.execute("UPDATE imap_actions SET state='conflict',detail='Cancelled: message, destination or junk filtering decision changed'
              WHERE account=? AND id=? AND state='pending'",params![account,entry.id])?;
        Ok(false)
    }
    pub(crate) fn junk_save_original(
        &mut self,
        account: &str,
        id: i64,
        source: &mut (impl std::io::Read + std::io::Seek),
    ) -> Result<()> {
        let size = source.seek(std::io::SeekFrom::End(0))?;
        let bytes =
            i32::try_from(size).context("Quarantine original exceeds the local database limit")?;
        ensure!(bytes > 0, "Could not preserve an empty original");
        source.rewind()?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            tx.execute(
                "UPDATE mail_junk_quarantine SET original=?,expires=unixepoch()+2592000
              WHERE account=? AND action_id=?",
                params![rusqlite::blob::ZeroBlob(bytes), account, id]
            )? == 1,
            "Unknown quarantine action"
        );
        {
            let mut blob = tx.blob_open(
                rusqlite::MAIN_DB,
                "mail_junk_quarantine",
                "original",
                id,
                false,
            )?;
            ensure!(
                std::io::copy(source, &mut blob)? == size,
                "The quarantine original changed before it was saved"
            );
        }
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn junk_original(&self, account: &str, id: i64) -> Result<rusqlite::blob::Blob<'_>> {
        let available: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM mail_junk_quarantine
              WHERE account=? AND action_id=? AND original IS NOT NULL
              AND expires>unixepoch())",
            params![account, id],
            |row| row.get(0),
        )?;
        ensure!(
            available,
            "Quarantine copy is unavailable or its 30-day recovery period has expired"
        );
        Ok(self.db.blob_open(
            rusqlite::MAIN_DB,
            "mail_junk_quarantine",
            "original",
            id,
            true,
        )?)
    }
    pub(crate) fn junk_preflight_failed(&self, account: &str, id: i64, detail: &str) -> Result<()> {
        self.db.execute("UPDATE imap_actions SET state='failed',detail=? WHERE account=? AND id=? AND state='pending'",params![detail,account,id])?;
        Ok(())
    }
}
