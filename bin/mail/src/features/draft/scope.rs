//! Exchange local drafts belong to the selected mailbox across changes to Send permission.
use super::*;
use crate::features::transport::Account;

impl Store {
    pub fn for_account(root: &Path, account: &Account) -> Result<(Self, Vec<Entry>)> {
        if account.ews().is_some() || account.graph().is_some() {
            return Self::for_sender(root, account);
        }
        let incoming = account
            .has_incoming()
            .then(|| account.incoming_key())
            .transpose()?;
        let sender = account
            .has_outgoing()
            .then(|| account.sender_key())
            .transpose()?;
        Self::open(root, incoming.as_deref(), sender.as_deref())
    }

    /// A cloud attachment or outbox acknowledgement already belongs to a sender.
    pub fn for_sender(root: &Path, account: &Account) -> Result<(Self, Vec<Entry>)> {
        let sender = account.sender_key()?;
        if account.ews().is_none() && account.graph().is_none() {
            return Self::open(root, account.incoming_key().ok().as_deref(), Some(&sender));
        }
        let incoming = account.incoming_key()?;
        let path = Self::path(root, Some(&incoming), Some(&sender))?;
        let previous = Self::path(root, Some(&incoming), None)?;
        let mut db = Self::database(&path)?;
        if previous.try_exists()? || previous.with_extension("json").try_exists()? {
            // Finish the same schema/legacy JSON upgrade that the old editor would run.
            drop(Self::database(&previous)?);
            merge(&mut db, &previous).map_err(|error| anyhow::anyhow!(
                "Could not merge the local draft databases {} and {}. Both locations were preserved. {error:#}",
                previous.display(), path.display()
            ))?;
        }
        Self::load(&path, db)
    }
}

fn merge(db: &mut Connection, previous: &Path) -> Result<()> {
    db.execute(
        "ATTACH DATABASE ? AS previous",
        [previous.as_os_str().as_encoded_bytes()],
    )?;
    // SQLite's super-journal commits both on-disk databases atomically on restart.
    for pragma in [
        "PRAGMA main.journal_mode=DELETE",
        "PRAGMA previous.journal_mode=DELETE",
    ] {
        ensure!(
            db.query_row(pragma, [], |r| r.get::<_, String>(0))? == "delete",
            "Could not enable atomic draft migration"
        );
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Only exact duplicates are skipped. A different payload with the same key
    // hits its UNIQUE constraint and rolls back the whole merge, including deletes.
    tx.execute_batch("
        INSERT INTO main.drafts(id,version,fields)
          SELECT p.id,p.version,p.fields FROM previous.drafts p WHERE NOT EXISTS
          (SELECT 1 FROM main.drafts c WHERE c.id=p.id AND c.version=p.version AND c.fields=p.fields)
          ORDER BY p.rowid;
        INSERT INTO main.snapshots(draft,id,bytes)
          SELECT p.draft,p.id,p.bytes FROM previous.snapshots p WHERE NOT EXISTS
          (SELECT 1 FROM main.snapshots c WHERE c.draft=p.draft AND c.id=p.id AND c.bytes=p.bytes);
        INSERT INTO main.server_drafts(id,base,conflict,choice,intent)
          SELECT p.id,p.base,p.conflict,p.choice,p.intent FROM previous.server_drafts p WHERE NOT EXISTS
          (SELECT 1 FROM main.server_drafts c WHERE c.id=p.id AND c.base IS p.base
           AND c.conflict IS p.conflict AND c.choice IS p.choice AND c.intent IS p.intent);
        INSERT OR IGNORE INTO main.legacy_imports(digest) SELECT digest FROM previous.legacy_imports;
        DELETE FROM previous.snapshots;
        DELETE FROM previous.server_drafts;
        DELETE FROM previous.drafts;
    ")?;
    tx.commit()?;
    db.execute_batch("DETACH DATABASE previous")?;
    Ok(())
}

#[cfg(test)]
mod tests;
