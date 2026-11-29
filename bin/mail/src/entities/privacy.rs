//! Per-receiving-account pins and explicitly approved sender/domain image rules.
mod sender;
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, params};
pub(crate) use sender::{Concern, Identity, domain};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path};

#[derive(Debug, Clone, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Boundary {
    pub service: String,
    pub selector: String,
    pub key: String,
}
impl Boundary {
    pub(crate) fn normalized(mut self) -> Result<Option<Self>> {
        if [&self.service, &self.selector, &self.key]
            .iter()
            .all(|v| v.trim().is_empty())
        {
            return Ok(None);
        }
        self.service = domain(self.service.trim())
            .ok_or_else(|| anyhow::anyhow!("Invalid receiver domain"))?;
        let selector = self.selector.trim().to_ascii_lowercase();
        self.selector = if let Some((s, d)) = selector.split_once("._domainkey.") {
            format!(
                "{}._domainkey.{}",
                domain(s).ok_or_else(|| anyhow::anyhow!("Invalid DKIM selector"))?,
                domain(d).ok_or_else(|| anyhow::anyhow!("Invalid signing domain"))?
            )
        } else {
            domain(&selector).ok_or_else(|| anyhow::anyhow!("Invalid DKIM selector"))?
        };
        self.key = self.key.split_whitespace().collect();
        let key = STANDARD.decode(&self.key)?;
        ensure!(
            (128..=2048).contains(&key.len()),
            "Enter the receiver’s base64 RSA public key (p= value)"
        );
        Ok(Some(self))
    }
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Scope {
    Address,
    Domain,
}
impl Scope {
    fn wire(self) -> i64 {
        if self == Self::Address { 0 } else { 1 }
    }
}
#[derive(Debug, Clone, Default, Hash, PartialEq, Eq)]
pub(crate) struct Policy {
    pub boundary: Option<Boundary>,
    pub rules: BTreeSet<(Scope, String)>,
}
impl Policy {
    pub(crate) fn allows(&self, id: &Identity) -> bool {
        id.address
            .as_ref()
            .is_some_and(|a| self.rules.contains(&(Scope::Address, a.clone())))
            || id
                .domain
                .as_ref()
                .is_some_and(|d| self.rules.contains(&(Scope::Domain, d.clone())))
    }
}
pub(crate) struct Store(Connection);
impl Store {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS boundary(account TEXT PRIMARY KEY,service TEXT NOT NULL,selector TEXT NOT NULL,public_key TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS image_rule(account TEXT NOT NULL,scope INTEGER NOT NULL CHECK(scope IN (0,1)),value TEXT NOT NULL,PRIMARY KEY(account,scope,value));")?;
        Ok(Self(db))
    }
    pub(crate) fn load(&self, account: &str) -> Result<Policy> {
        let boundary = self
            .0
            .query_row(
                "SELECT service,selector,public_key FROM boundary WHERE account=?",
                [account],
                |r| {
                    Ok(Boundary {
                        service: r.get(0)?,
                        selector: r.get(1)?,
                        key: r.get(2)?,
                    })
                },
            )
            .optional()?;
        let rules = self
            .0
            .prepare("SELECT scope,value FROM image_rule WHERE account=?")?
            .query_map([account], |r| {
                Ok((
                    if r.get::<_, i64>(0)? == 0 {
                        Scope::Address
                    } else {
                        Scope::Domain
                    },
                    r.get(1)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Policy { boundary, rules })
    }
    pub(crate) fn boundary(&self, account: &str, pin: Option<&Boundary>) -> Result<()> {
        if let Some(p) = pin {
            self.0.execute("INSERT INTO boundary VALUES (?,?,?,?) ON CONFLICT(account) DO UPDATE SET service=excluded.service,selector=excluded.selector,public_key=excluded.public_key",params![account,p.service,p.selector,p.key])?;
        } else {
            self.0
                .execute("DELETE FROM boundary WHERE account=?", [account])?;
        }
        Ok(())
    }
    pub(crate) fn rule(&self, account: &str, scope: Scope, value: &str, add: bool) -> Result<()> {
        let sql = if add {
            "INSERT OR IGNORE INTO image_rule(account,scope,value) VALUES (?,?,?)"
        } else {
            "DELETE FROM image_rule WHERE account=? AND scope=? AND value=?"
        };
        self.0.execute(sql, params![account, scope.wire(), value])?;
        Ok(())
    }
}
