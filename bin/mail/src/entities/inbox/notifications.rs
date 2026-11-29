//! A committed INBOX receipt contributes once to one pending group per account.
use super::Store;
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub account: String,
    pub folder: String,
    pub epoch: u32,
    pub uid: u32,
}
#[derive(Clone, Debug)]
pub(crate) struct Group {
    pub target: Target,
    pub count: i64,
    pub token: Uuid,
}

pub(super) fn enqueue(
    db: &Connection,
    account: &str,
    folder: &str,
    epoch: u32,
    uid: u32,
    count: u32,
) -> Result<()> {
    db.execute("INSERT INTO mail_desktop_pending VALUES(?1,?2,?3,?4,?5)
        ON CONFLICT(account) DO UPDATE SET folder=excluded.folder,epoch=excluded.epoch,uid=excluded.uid,
        pending=CASE WHEN mail_desktop_pending.epoch=excluded.epoch THEN pending+excluded.pending ELSE excluded.pending END",
        params![account,folder,epoch,uid,count])?;
    Ok(())
}
impl Store {
    pub(crate) fn pending_notices(&self) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM mail_desktop_pending WHERE pending>0)",
            [],
            |r| r.get(0),
        )?)
    }
    pub(crate) fn claim_notices(&mut self) -> Result<Vec<Group>> {
        if !self.pending_notices()? {
            return Ok(vec![]);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let groups = {
            let mut query = tx.prepare(
                "SELECT account,folder,epoch,uid,pending FROM mail_desktop_pending WHERE pending>0",
            )?;
            query
                .query_map([], |r| {
                    Ok(Group {
                        target: Target {
                            account: r.get(0)?,
                            folder: r.get(1)?,
                            epoch: r.get(2)?,
                            uid: r.get(3)?,
                        },
                        count: r.get(4)?,
                        token: Uuid::new_v4(),
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        tx.execute(
            "DELETE FROM mail_desktop_targets WHERE created<unixepoch()-2592000",
            [],
        )?;
        for group in &groups {
            let t = &group.target;
            tx.execute("INSERT INTO mail_desktop_targets(token,account,folder,epoch,uid,in_flight) VALUES(?,?,?,?,?,?)",params![group.token.to_string(),t.account,t.folder,t.epoch,t.uid,group.count])?;
        }
        tx.execute(
            "UPDATE mail_desktop_pending SET pending=0 WHERE pending>0",
            [],
        )?;
        tx.commit()?;
        Ok(groups)
    }
    pub(crate) fn complete_notice(&self, token: Uuid) -> Result<()> {
        self.db.execute(
            "UPDATE mail_desktop_targets SET in_flight=0 WHERE token=?",
            [token.to_string()],
        )?;
        Ok(())
    }
    /// Called under the desktop publisher's process lock after the previous owner exited.
    /// Keep old action tokens valid in case the desktop had already accepted the request.
    pub(crate) fn recover_notices(&mut self) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("UPDATE mail_desktop_pending AS p SET pending=p.pending+
            (SELECT sum(t.in_flight) FROM mail_desktop_targets t WHERE t.account=p.account AND t.epoch=p.epoch AND t.in_flight>0)
            WHERE EXISTS (SELECT 1 FROM mail_desktop_targets t WHERE t.account=p.account AND t.epoch=p.epoch AND t.in_flight>0)",[])?;
        tx.execute(
            "UPDATE mail_desktop_targets SET in_flight=0 WHERE in_flight>0",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn retry_notice(&mut self, group: &Group) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute(
            "DELETE FROM mail_desktop_targets WHERE token=? AND in_flight>0",
            [group.token.to_string()],
        )? == 1
        {
            tx.execute(
                "UPDATE mail_desktop_pending SET pending=pending+? WHERE account=? AND epoch=?",
                params![group.count, group.target.account, group.target.epoch],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn notice_target(&self, token: Uuid) -> Result<Option<Target>> {
        Ok(self.db.query_row("SELECT account,folder,epoch,uid FROM mail_desktop_targets WHERE token=? AND created>=unixepoch()-2592000",
            [token.to_string()],|r|Ok(Target{account:r.get(0)?,folder:r.get(1)?,epoch:r.get(2)?,uid:r.get(3)?})).optional()?)
    }
}
