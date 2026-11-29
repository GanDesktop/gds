use super::{Frozen, Policy, Store};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Pending,
    Declined,
    Outbox(String),
}

fn decision(db: &Connection, fingerprint: &str) -> Result<Decision> {
    Ok(db.query_row(
        "SELECT m.delivery FROM receipt_decisions d LEFT JOIN messages m ON m.id=d.item WHERE d.fingerprint=?",
        [fingerprint],|row| row.get::<_,Option<String>>(0),
    ).optional()?.map_or(Decision::Pending, |value| value.map_or(Decision::Declined,Decision::Outbox)))
}

impl Store {
    pub(crate) fn receipt(&self, fingerprint: &str) -> Result<Decision> {
        decision(&self.db, fingerprint)
    }

    pub(crate) fn decide_receipt(
        &mut self,
        fingerprint: &str,
        raw: Option<Frozen>,
        archive_account: &str,
        policy: Policy,
        folder: Option<&str>,
    ) -> Result<Option<Uuid>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if decision(&tx, fingerprint)? != Decision::Pending {
            return Ok(None);
        }
        let id = raw
            .map(|raw| {
                Self::insert(
                    &tx,
                    &self.account,
                    raw,
                    None,
                    Some(archive_account),
                    policy,
                    folder,
                )
            })
            .transpose()?;
        tx.execute(
            "INSERT INTO receipt_decisions(fingerprint,item) VALUES(?,?)",
            params![fingerprint, id.map(|id| id.to_string())],
        )?;
        tx.commit()?;
        Ok(id)
    }
}
