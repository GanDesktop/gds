//! POP3 identities and receipts are independent of IMAP UIDVALIDITY and message headers.
use super::accounts::Endpoint;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Settings {
    pub name: String,
    pub endpoint: Endpoint,
    pub window: u16,
    pub keep_days: Option<u16>,
}
impl Settings {
    pub fn normalize(&mut self) -> Result<()> {
        self.name = self.name.trim().to_owned();
        ensure!(
            !self.name.is_empty()
                && self.name.len() <= 160
                && !self.name.chars().any(char::is_control),
            "Enter a POP3 account name"
        );
        ensure!(
            (1..=1000).contains(&self.window),
            "The download window must be 1 to 1000 messages"
        );
        self.endpoint.normalize()
    }
}
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Source {
    pub id: Uuid,
    pub settings: Settings,
    pub folder: String,
    pub revision: i64,
    #[serde(skip)]
    pub credential: Uuid,
}
#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct Candidate {
    pub uidl: String,
    pub subject: String,
    pub bytes: u64,
    pub archived_at: i64,
}
#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct Preview {
    pub token: Uuid,
    pub source: Uuid,
    pub revision: i64,
    pub rows: Vec<Candidate>,
}
pub(crate) struct Store(Connection);
impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        let mut db = Connection::open(dir.join("pop3.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(10))?;
        db.pragma_update(None, "foreign_keys", true)?;
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        ensure!(version <= 1, "This POP3 database needs a newer GDS Mail");
        if version == 0 {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
            ensure!(version <= 1, "This POP3 database needs a newer GDS Mail");
            if version == 0 {
                tx.execute_batch(include_str!("pop3/schema.sql"))?;
                tx.pragma_update(None, "user_version", 1)?;
            }
            tx.commit()?;
        }
        Ok(Self(db))
    }
    pub fn sources(&self) -> Result<Vec<Source>> {
        let mut q = self
            .0
            .prepare("SELECT id,settings,folder,revision,credential FROM sources ORDER BY rowid")?;
        let mut rows = q.query([])?;
        let mut result = vec![];
        while let Some(r) = rows.next()? {
            result.push(Source {
                id: Uuid::parse_str(&r.get::<_, String>(0)?)?,
                settings: serde_json::from_str(&r.get::<_, String>(1)?)?,
                folder: r.get(2)?,
                revision: r.get(3)?,
                credential: Uuid::parse_str(&r.get::<_, String>(4)?)?,
            });
        }
        Ok(result)
    }
    pub fn source(&self, id: Uuid) -> Result<Source> {
        self.sources()?
            .into_iter()
            .find(|p| p.id == id)
            .context("Unknown POP3 account")
    }
    pub fn save(&mut self, source: &Source, previous: Option<&Source>) -> Result<()> {
        let id = source.id.to_string();
        let credential = source.credential.to_string();
        let settings = serde_json::to_string(&source.settings)?;
        let tx = self.0.transaction()?;
        match previous {
            Some(old) => {
                ensure!(tx.execute("UPDATE sources SET settings=?,revision=?,credential=? WHERE id=? AND revision=?",
                    params![settings,source.revision,credential,id,old.revision])?==1,"POP3 settings changed. Reopen the account");
                if old.credential != source.credential {
                    tx.execute(
                        "INSERT OR IGNORE INTO retired VALUES(?,?)",
                        params![id, old.credential.to_string()],
                    )?;
                }
                tx.execute("DELETE FROM previews WHERE source=?", [&id])?;
            }
            None => {
                tx.execute(
                    "INSERT INTO sources VALUES(?,?,?,?,?)",
                    params![id, settings, source.folder, source.revision, credential],
                )?;
            }
        }
        tx.execute(
            "DELETE FROM retired WHERE source=? AND credential=?",
            params![id, credential],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn remove(&mut self, p: &Source) -> Result<()> {
        let tx = self.0.transaction()?;
        ensure!(
            tx.execute(
                "DELETE FROM sources WHERE id=? AND revision=?",
                params![p.id.to_string(), p.revision]
            )? == 1,
            "Account changed"
        );
        tx.execute(
            "INSERT OR IGNORE INTO retired VALUES(?,?)",
            params![p.id.to_string(), p.credential.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn stage(&self, id: Uuid, credential: Uuid) -> Result<()> {
        self.0.execute(
            "INSERT OR IGNORE INTO retired VALUES(?,?)",
            params![id.to_string(), credential.to_string()],
        )?;
        Ok(())
    }
    pub fn retired(&self, id: Uuid) -> Result<Vec<String>> {
        Ok(self
            .0
            .prepare("SELECT credential FROM retired WHERE source=?")?
            .query_map([id.to_string()], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn cleared(&self, id: Uuid, credential: &str) -> Result<()> {
        self.0.execute(
            "DELETE FROM retired WHERE source=? AND credential=?",
            params![id.to_string(), credential],
        )?;
        Ok(())
    }
    pub fn record(
        &self,
        id: Uuid,
        uidl: &str,
        letter: &str,
        subject: &str,
        bytes: u64,
        now: i64,
    ) -> Result<()> {
        self.0.execute("INSERT INTO receipts VALUES(?,?,?,?,?,?) ON CONFLICT(source,uidl) DO UPDATE SET letter=excluded.letter,subject=excluded.subject,octets=excluded.octets,archived_at=excluded.archived_at WHERE receipts.letter!=excluded.letter",
            params![id.to_string(),uidl,letter,subject,i64::try_from(bytes)?,now])?;
        Ok(())
    }
    pub fn receipt(&self, id: Uuid, uidl: &str) -> Result<Option<(String, Candidate)>> {
        Ok(self
            .0
            .query_row(
                "SELECT letter,subject,octets,archived_at FROM receipts WHERE source=? AND uidl=?",
                params![id.to_string(), uidl],
                |r| {
                    Ok((
                        r.get(0)?,
                        Candidate {
                            uidl: uidl.to_owned(),
                            subject: r.get(1)?,
                            bytes: r.get::<_, u32>(2)?.into(),
                            archived_at: r.get(3)?,
                        },
                    ))
                },
            )
            .optional()?)
    }
    pub fn preview(&self, plan: &Preview) -> Result<()> {
        self.0.execute("INSERT INTO previews VALUES(?,?,?) ON CONFLICT(source) DO UPDATE SET token=excluded.token,plan=excluded.plan",
            params![plan.source.to_string(),plan.token.to_string(),serde_json::to_string(plan)?])?;
        Ok(())
    }
    pub fn reviewed(&self, id: Uuid, token: Uuid) -> Result<Preview> {
        let json: String = self
            .0
            .query_row(
                "SELECT plan FROM previews WHERE source=? AND token=?",
                params![id.to_string(), token.to_string()],
                |r| r.get(0),
            )
            .optional()?
            .context("Deletion preview expired. Preview again")?;
        Ok(serde_json::from_str(&json)?)
    }
    pub fn consume(&self, id: Uuid, token: Uuid) -> Result<()> {
        ensure!(
            self.0.execute(
                "DELETE FROM previews WHERE source=? AND token=?",
                params![id.to_string(), token.to_string()]
            )? == 1,
            "Deletion preview expired. Preview again"
        );
        Ok(())
    }
}
