//! Only fixed categories enter this journal. Protocol replies and message data have no field here.
use anyhow::Result;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Level {
    Off,
    #[default]
    Errors,
    Activity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Check {
    Imap,
    Smtp,
    ImapQuota,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Outcome {
    Ok,
    Authentication,
    SmtpAuthDisabled,
    Connection,
    Dns,
    ProxyAuthentication,
    Proxy,
    Tls,
    Quota,
    Server,
    Unsupported,
    NotConfigured,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Event {
    pub check: Check,
    pub outcome: Outcome,
}

impl Event {
    fn failed(self) -> bool {
        !matches!(
            self.outcome,
            Outcome::Ok | Outcome::Unsupported | Outcome::NotConfigured
        )
    }
}

pub(crate) struct Store(Connection);
#[derive(Serialize)]
struct Report<'a> {
    format_version: u32,
    application_version: &'static str,
    log_level: Level,
    connection_checks: &'a [Event],
    recent_events_oldest_first: Vec<Event>,
}

pub(crate) fn journal() -> Result<Store> {
    Store::open(&crate::shared::data::data_dir()?)
}
pub(crate) fn record(check: Check, outcome: Outcome) {
    // Diagnostics must never change whether a server operation succeeds or is retried.
    if let Ok(mut db) = journal() {
        let _ = db.record(Event { check, outcome });
    }
}

impl Store {
    pub(crate) fn open(directory: &Path) -> Result<Self> {
        let db = Connection::open(directory.join("diagnostics.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS settings(id INTEGER PRIMARY KEY CHECK(id=1), level INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY, is_error INTEGER NOT NULL, category TEXT NOT NULL);
            INSERT OR IGNORE INTO settings VALUES(1,1);")?;
        Ok(Self(db))
    }

    pub(crate) fn level(&self) -> Result<Level> {
        Self::read_level(&self.0)
    }
    fn read_level(db: &Connection) -> Result<Level> {
        Ok(
            db.query_row("SELECT level FROM settings WHERE id=1", [], |r| {
                Ok(match r.get::<_, i64>(0)? {
                    1 => Level::Errors,
                    2 => Level::Activity,
                    _ => Level::Off,
                })
            })?,
        )
    }

    pub(crate) fn set_level(&mut self, level: Level) -> Result<()> {
        let tx = self.0.transaction()?;
        let code = match level {
            Level::Off => 0,
            Level::Errors => 1,
            Level::Activity => 2,
        };
        tx.execute("UPDATE settings SET level=? WHERE id=1", [code])?;
        tx.execute(
            "DELETE FROM events WHERE ?=0 OR (?=1 AND is_error=0)",
            [code, code],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn clear(&self) -> Result<()> {
        self.0.execute("DELETE FROM events", [])?;
        Ok(())
    }

    pub(crate) fn record(&mut self, event: Event) -> Result<()> {
        let tx = self.0.transaction()?;
        tx.execute("INSERT INTO events(is_error,category) SELECT ?1,?2 FROM settings WHERE level=2 OR (level=1 AND ?1)",params![event.failed(),serde_json::to_string(&event)?])?;
        tx.execute("DELETE FROM events WHERE id < (SELECT id FROM events ORDER BY id DESC LIMIT 1 OFFSET 47)",[])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn preview(&mut self, checks: &[Event]) -> Result<String> {
        let tx = self.0.transaction()?;
        let level = Self::read_level(&tx)?;
        let mut events = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT category FROM events ORDER BY id")?;
            for raw in stmt.query_map([], |row| row.get::<_, String>(0))? {
                // Never copy an opaque string into an export, even from an older or edited database.
                let event: Event = serde_json::from_str(&raw?)
                    .map_err(|_| anyhow::anyhow!("Unrecognized diagnostic record"))?;
                events.push(event);
            }
        }
        tx.commit()?;
        Ok(serde_json::to_string_pretty(&Report {
            format_version: 1,
            application_version: env!("CARGO_PKG_VERSION"),
            log_level: level,
            connection_checks: checks,
            recent_events_oldest_first: events,
        })? + "\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_bound_events_and_remove_rows_on_downgrade_and_clear() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let mut journal = Store::open(directory.path())?;
        let ok = Event {
            check: Check::Imap,
            outcome: Outcome::Ok,
        };
        let blocked = Event {
            check: Check::Smtp,
            outcome: Outcome::Authentication,
        };
        assert_eq!(journal.level()?, Level::Errors);
        journal.record(ok)?;
        journal.record(blocked)?;
        assert_eq!(journal.preview(&[])?.matches("\"outcome\"").count(), 1);
        journal.set_level(Level::Activity)?;
        for _ in 0..60 {
            journal.record(ok)?;
        }
        journal.record(blocked)?;
        assert_eq!(journal.preview(&[])?.matches("\"outcome\"").count(), 48);
        journal.set_level(Level::Errors)?;
        assert_eq!(journal.preview(&[])?.matches("\"outcome\"").count(), 1);
        journal.set_level(Level::Off)?;
        journal.record(blocked)?;
        assert_eq!(Store::open(directory.path())?.level()?, Level::Off);
        assert!(!journal.preview(&[])?.contains("authentication"));
        assert!(journal.preview(&[blocked])?.contains("authentication"));
        journal.set_level(Level::Activity)?;
        journal.record(ok)?;
        journal.clear()?;
        assert!(!journal.preview(&[])?.contains("\"outcome\""));
        Ok(())
    }

    #[test]
    fn malformed_storage_never_passes_unknown_data_into_a_report_or_error() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut journal = Store::open(dir.path())?;
        journal.0.execute(
            "INSERT INTO events(is_error,category) VALUES (1,?1)",
            [r#"{"check":"imap","outcome":"PrivateMarker"}"#],
        )?;
        let error = journal.preview(&[]).unwrap_err();
        assert!(!format!("{error:#}").contains("PrivateMarker"));
        Ok(())
    }
}
