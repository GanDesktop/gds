//! Per-account CalDAV projections. Replacing a snapshot never clears the delivery history.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Source {
    pub id: String,
    #[serde(skip_serializing)]
    pub credential: String,
    pub name: String,
    pub url: String,
    pub login: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Occurrence {
    pub href: String,
    pub etag: String,
    pub uid: String,
    pub rid: String,
    pub title: String,
    pub start: String,
    pub end: String,
    pub alarms: Vec<i64>,
    pub editable: bool,
}
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub rows: Vec<Occurrence>,
    pub writable: Option<bool>,
}
pub(crate) struct Store(Connection);
impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        let db = Connection::open(dir.join("calendars.sqlite3"))?;
        db.busy_timeout(std::time::Duration::from_secs(4))?;
        db.execute_batch("PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS calendars(id TEXT PRIMARY KEY, owner TEXT NOT NULL, credential TEXT NOT NULL,name TEXT NOT NULL,url TEXT NOT NULL,login TEXT NOT NULL, snapshot TEXT NOT NULL,denied INTEGER NOT NULL DEFAULT 0,UNIQUE(owner,url,login));
        CREATE TABLE IF NOT EXISTS calendar_checks(calendar TEXT PRIMARY KEY REFERENCES calendars(id) ON DELETE CASCADE, at INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS delivered(calendar TEXT NOT NULL REFERENCES calendars(id) ON DELETE CASCADE, uid TEXT NOT NULL, rid TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(calendar,uid,rid,at));")?;
        Ok(Self(db))
    }
    pub fn list(&self, owner: &str) -> Result<Vec<Source>> {
        let mut stmt = self.0.prepare(
            "SELECT id,name,url,login,credential FROM calendars WHERE owner=? ORDER BY name,id",
        )?;
        Ok(stmt
            .query_map([owner], |r| {
                Ok(Source {
                    id: r.get(0)?,
                    credential: r.get(4)?,
                    name: r.get(1)?,
                    url: r.get(2)?,
                    login: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn source(&self, owner: &str, id: &str) -> Result<Source> {
        self.list(owner)?
            .into_iter()
            .find(|s| s.id == id)
            .context("Calendar is not linked to this account")
    }
    pub fn add(&self, owner: &str, s: &Source, snap: &Snapshot) -> Result<()> {
        self.0.execute("INSERT INTO calendars(id,owner,name,url,login,snapshot,credential) VALUES(?,?,?,?,?,?,?)",params![s.id,owner,s.name,s.url,s.login,serde_json::to_string(snap)?,s.credential])?;
        Ok(())
    }
    pub fn snapshot(&self, owner: &str, id: &str) -> Result<(Snapshot, i64)> {
        let (json, denied): (String, i64) = self
            .0
            .query_row(
                "SELECT snapshot,denied FROM calendars WHERE owner=? AND id=?",
                params![owner, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .context("Unknown calendar in this account")?;
        Ok((serde_json::from_str(&json)?, denied))
    }
    pub fn update(&self, owner: &str, id: &str, snap: &Snapshot) -> Result<()> {
        ensure!(
            self.0.execute(
                "UPDATE calendars SET snapshot=?,denied=0 WHERE owner=? AND id=?",
                params![serde_json::to_string(snap)?, owner, id]
            )? == 1,
            "Calendar was disconnected"
        );
        Ok(())
    }
    pub fn denied(&self, owner: &str, id: &str, access: i64) -> Result<()> {
        self.0.execute(
            "UPDATE calendars SET denied=? WHERE owner=? AND id=?",
            params![access, owner, id],
        )?;
        Ok(())
    }
    pub fn forget(&self, owner: &str, id: &str) -> Result<()> {
        self.0.execute(
            "DELETE FROM calendars WHERE owner=? AND id=?",
            params![owner, id],
        )?;
        Ok(())
    }
    /// Claim background collection checks across windows. An unclaimed due alarm
    /// gets a fresh server check before delivery even in between regular polls.
    pub fn poll(&self, owner: &str, id: &str, now: i64) -> Result<(bool, bool)> {
        let pending:bool=self.0.query_row("SELECT EXISTS(
            SELECT 1 FROM calendars c, json_each(c.snapshot,'$.rows') r, json_each(r.value,'$.alarms') a
            WHERE c.id=? AND c.owner=? AND c.denied!=2 AND a.value BETWEEN ? AND ? AND NOT EXISTS(
                SELECT 1 FROM delivered WHERE calendar=c.id AND uid=json_extract(r.value,'$.uid')
                AND rid=json_extract(r.value,'$.rid') AND at=a.value))",
            params![id,owner,now-86400,now],|r|r.get(0))?;
        let checked = self.0.execute(
            "INSERT INTO calendar_checks(calendar,at)
            SELECT id,? FROM calendars WHERE id=? AND owner=? AND denied!=2
            ON CONFLICT(calendar) DO UPDATE SET at=excluded.at WHERE calendar_checks.at<=?",
            params![now, id, owner, now - if pending { 15 } else { 300 }],
        )? == 1;
        Ok((checked, pending))
    }
    /// Deliver once even when two workspaces wake together. Ignore alarms older than one day.
    pub fn due(&mut self, owner: &str, now: i64, deferred: &[String]) -> Result<Vec<String>> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut notes = Vec::new();
        tx.execute("DELETE FROM delivered WHERE at < ?", [now - 86400])?;
        let mut stmt =
            tx.prepare("SELECT id,snapshot FROM calendars WHERE owner=? AND denied!=2")?;
        for row in stmt.query_map([owner], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })? {
            let (id, value) = row?;
            if deferred.contains(&id) {
                continue;
            }
            for event in serde_json::from_str::<Snapshot>(&value)?.rows {
                for at in event
                    .alarms
                    .iter()
                    .filter(|&&t| (now - 86400..=now).contains(&t))
                {
                    if tx.execute(
                        "INSERT OR IGNORE INTO delivered VALUES(?,?,?,?)",
                        params![id, event.uid, event.rid, at],
                    )? == 1
                    {
                        notes.push(event.title.clone());
                    }
                }
            }
        }
        drop(stmt);
        tx.commit()?;
        Ok(notes)
    }
}
