//! Rollback copies belong to one account and ManageSieve endpoint. Preparing a
//! record before SETACTIVE makes a lost success response recoverable after restart.
use crate::entities::accounts::{Endpoint, Security};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub(crate) struct Site {
    pub host: String,
    pub port: u16,
    pub security: Security,
}
impl Site {
    pub(crate) fn normalize(mut self, user: &str) -> Result<Self> {
        let mut endpoint = Endpoint {
            host: self.host,
            port: self.port,
            security: self.security,
            user: user.to_owned(),
        };
        endpoint.normalize()?;
        self.host = endpoint.host;
        Ok(self)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Active {
    pub name: Option<String>,
    pub digest: String,
    pub text: String,
}
impl Active {
    pub(crate) fn token(&self) -> Result<String> {
        Ok(serde_json::to_string(&(&self.name, &self.digest))?)
    }
}
pub(crate) struct Store(Connection);
impl Store {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(8))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS sieve_sites(account TEXT PRIMARY KEY,site TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS sieve_changes(id INTEGER PRIMARY KEY,account TEXT NOT NULL,site TEXT NOT NULL,prior TEXT NOT NULL,activated TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS sieve_recent ON sieve_changes(account,site,activated,id);")?;
        Ok(Self(db))
    }
    pub(crate) fn site(&self, account: &str) -> Result<Option<Site>> {
        self.0
            .query_row(
                "SELECT site FROM sieve_sites WHERE account=?",
                [account],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(|s| Ok(serde_json::from_str(&s)?))
            .transpose()
    }
    pub(crate) fn set(&self, account: &str, site: &Site) -> Result<()> {
        self.0.execute("INSERT INTO sieve_sites VALUES(?,?) ON CONFLICT(account) DO UPDATE SET site=excluded.site",params![account,serde_json::to_string(site)?])?;
        Ok(())
    }
    pub(crate) fn prepare(
        &self,
        account: &str,
        site: &Site,
        prior: &Active,
        target: &Active,
    ) -> Result<i64> {
        ensure!(
            prior.token()? != target.token()?,
            "This script is already active"
        );
        self.0.execute(
            "INSERT INTO sieve_changes(account,site,prior,activated) VALUES(?,?,?,?)",
            params![
                account,
                serde_json::to_string(site)?,
                serde_json::to_string(prior)?,
                target.token()?
            ],
        )?;
        Ok(self.0.last_insert_rowid())
    }
    pub(crate) fn rollback(
        &self,
        account: &str,
        site: &Site,
        active: &Active,
    ) -> Result<Option<(i64, Active)>> {
        let row = self
            .0
            .query_row(
                "SELECT id, prior FROM sieve_changes WHERE account=? AND site=? AND activated=?
             ORDER BY id DESC LIMIT 1",
                params![account, serde_json::to_string(site)?, active.token()?],
                |r| Ok((r.get(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        row.map(|(id, json)| {
            Ok((
                id,
                serde_json::from_str(&json).context("Unreadable local Sieve rollback copy")?,
            ))
        })
        .transpose()
    }
    pub(crate) fn forget_change(&self, id: i64, account: &str) -> Result<()> {
        self.0.execute(
            "DELETE FROM sieve_changes WHERE id=? AND account=?",
            params![id, account],
        )?;
        Ok(())
    }
    pub(crate) fn clear(&mut self, account: &str) -> Result<()> {
        let tx = self.0.transaction()?;
        tx.execute("DELETE FROM sieve_changes WHERE account=?", [account])?;
        tx.execute("DELETE FROM sieve_sites WHERE account=?", [account])?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rollback_requires_the_same_account_site_name_and_source_digest() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sieve.sqlite3");
        let db = Store::open(&path)?;
        let site = Site {
            host: "mail.localhost".into(),
            port: 4190,
            security: Security::Starttls,
        };
        let none = Active {
            name: None,
            digest: "empty".into(),
            text: String::new(),
        };
        let active = Active {
            name: Some("rule".into()),
            digest: "one".into(),
            text: "keep;".into(),
        };
        db.set("profile-1", &site)?;
        db.set("profile-2", &site)?;
        let id = db.prepare("profile-1", &site, &none, &active)?;
        drop(db);
        let mut db = Store::open(&path)?;
        assert_eq!(
            db.rollback("profile-1", &site, &active)?,
            Some((id, none.clone()))
        );
        assert!(db.rollback("profile-2", &site, &active)?.is_none());
        assert!(
            db.rollback(
                "profile-1",
                &Site {
                    port: 4191,
                    ..site.clone()
                },
                &active
            )?
            .is_none()
        );
        assert!(
            db.rollback(
                "profile-1",
                &site,
                &Active {
                    digest: "edited".into(),
                    ..active.clone()
                }
            )?
            .is_none()
        );
        assert!(db.prepare("profile-1", &site, &active, &active).is_err());
        db.forget_change(id, "profile-2")?;
        assert!(db.rollback("profile-1", &site, &active)?.is_some());
        db.clear("profile-1")?;
        assert!(db.rollback("profile-1", &site, &active)?.is_none());
        assert_eq!(db.site("profile-2")?, Some(site));
        Ok(())
    }
}
