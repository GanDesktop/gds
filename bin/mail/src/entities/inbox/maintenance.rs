//! Repair disposable search projections from the retained IMAP headers and MIME.
use super::{Store, search::Scope};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior};
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct Check {
    pub cached_headers: i64,
    pub cached_originals: i64,
    pub search_initialized: bool,
    pub indexed: i64,
    pub pending: i64,
}

fn sources(db: &Connection) -> Result<()> {
    for name in ["imap_headers", "imap_messages", "imap_memberships"] {
        let sql = format!("PRAGMA integrity_check({name})");
        ensure!(
            db.query_row(&sql, [], |r| r.get::<_, String>(0))? == "ok",
            "Damaged mail source table {name}. Restore a backup before rebuilding the index"
        );
        ensure!(
            !db.prepare(&format!("PRAGMA foreign_key_check({name})"))?
                .exists([])?,
            "Missing mail source for {name}. Restore a backup before rebuilding the index"
        );
    }
    ensure!(!db.prepare("SELECT 1 FROM imap_headers h LEFT JOIN imap_memberships m USING(account,folder,uid_validity,uid) WHERE m.uid IS NULL LIMIT 1")?.exists([])?, "Missing local identity for a cached message");
    Ok(())
}

impl Store {
    pub(crate) fn check_search_storage(&mut self) -> Result<Check> {
        let tx = self.db.transaction()?;
        sources(&tx)?;
        let mut report = Check {
            cached_headers: tx.query_row("SELECT count(*) FROM imap_headers", [], |r| r.get(0))?,
            cached_originals: tx
                .query_row("SELECT count(*) FROM imap_messages", [], |r| r.get(0))?,
            search_initialized: tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name GLOB 'mail_search_*')",
                [],
                |r| r.get(0),
            )?,
            indexed: 0,
            pending: 0,
        };
        if report.search_initialized {
            tx.execute(
                "INSERT INTO mail_search_text(mail_search_text) VALUES('integrity-check')",
                [],
            )
            .context("Damaged full-text index. Rebuild the search index")?;
            ensure!(
                tx.query_row(
                    "SELECT count(*) FROM sqlite_schema WHERE type='trigger' AND name IN (
                'mail_search_header_insert','mail_search_header_update','mail_search_header_delete',
                'mail_search_body_insert','mail_search_body_update','mail_search_body_delete',
                'mail_search_unindex','mail_search_delete')",
                    [],
                    |r| r.get::<_, i64>(0)
                )? == 8,
                "Incomplete search indexing triggers. Rebuild the search index"
            );
            if tx.table_exists(None, "mail_search_properties")? {
                ensure!(!tx.prepare("SELECT 1 FROM mail_search_keys k LEFT JOIN mail_search_properties p USING(id) WHERE k.indexed=1 AND p.id IS NULL LIMIT 1")?.exists([])?,
                    "Incomplete search metadata. Rebuild the search index");
            }
            for missing in [
                "SELECT 1 FROM imap_headers h LEFT JOIN mail_search_keys k USING(account,folder,uid_validity,uid) WHERE k.id IS NULL LIMIT 1",
                "SELECT 1 FROM mail_search_keys k LEFT JOIN mail_search_text t ON t.rowid=k.id WHERE k.indexed=1 AND t.rowid IS NULL LIMIT 1",
                "SELECT 1 FROM mail_search_text t LEFT JOIN mail_search_keys k ON k.id=t.rowid WHERE k.id IS NULL OR k.indexed=0 LIMIT 1",
            ] {
                ensure!(
                    !tx.prepare(missing)?.exists([])?,
                    "Incomplete search index. Rebuild the search index"
                );
            }
            (report.indexed,report.pending)=tx.query_row("SELECT count(*) FILTER(WHERE indexed=1),count(*) FILTER(WHERE indexed=0) FROM mail_search_keys", [], |r|Ok((r.get(0)?,r.get(1)?)))?;
        }
        tx.commit()?;
        Ok(report)
    }

    pub(crate) fn repair_search_storage(&mut self) -> Result<Check> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        sources(&tx)?;
        tx.execute_batch(
            "DROP TRIGGER IF EXISTS mail_search_header_insert;
             DROP TRIGGER IF EXISTS mail_search_header_update;
             DROP TRIGGER IF EXISTS mail_search_header_delete;
             DROP TRIGGER IF EXISTS mail_search_body_insert;
             DROP TRIGGER IF EXISTS mail_search_body_update;
             DROP TRIGGER IF EXISTS mail_search_body_delete;
             DROP TRIGGER IF EXISTS mail_search_unindex;
             DROP TRIGGER IF EXISTS mail_search_delete;
             DROP TABLE IF EXISTS mail_search_properties;
             DROP TABLE IF EXISTS mail_search_text;
             DROP TABLE IF EXISTS mail_search_keys;",
        )?;
        tx.execute_batch(include_str!("search.sql"))?;
        tx.execute_batch(include_str!("search/properties.sql"))?;
        tx.commit()?;
        self.index_search(&Scope::default(), false, |_| true)?;
        self.check_search_storage()
    }
}
