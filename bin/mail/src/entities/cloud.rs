//! A compose draft carries only opaque attachment references. Authorization, source paths and
//! verified share identities stay in a local store scoped to the original sending account.
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{os::unix::ffi::OsStrExt, path::Path, time::Duration};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Reference {
    pub id: Uuid,
    pub name: String,
    pub size: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Grant {
    pub permissions: u32,
    pub share: String,
    pub url: String,
    pub etag: String,
    pub file_id: String,
    pub expires: String,
    pub protected: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Seal {
    pub id: Uuid,
    pub name: String,
    pub grant: Grant,
}
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Site {
    pub id: Uuid,
    pub base: String,
    pub login: String,
    #[serde(skip)]
    pub slot: Uuid,
}
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Asset {
    pub reference: Reference,
    pub draft: Uuid,
    pub site: Uuid,
    pub expires: String,
    pub protected: bool,
    pub state: String,
    pub grant: Option<Grant>,
    #[serde(skip)]
    pub path: Vec<u8>,
    #[serde(skip)]
    pub stamp: [i64; 4],
}
pub(crate) struct Store(Connection);
impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        let db = Connection::open(root.join("cloud.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS sites(id TEXT PRIMARY KEY,owner TEXT NOT NULL,base TEXT NOT NULL,login TEXT NOT NULL,slot TEXT NOT NULL, used INTEGER NOT NULL,UNIQUE(owner,base,login));
            CREATE TABLE IF NOT EXISTS uploads(id TEXT PRIMARY KEY,owner TEXT NOT NULL,draft TEXT NOT NULL,site TEXT NOT NULL REFERENCES sites(id),name TEXT NOT NULL,path BLOB NOT NULL,stamp TEXT NOT NULL,expires TEXT NOT NULL,protected INTEGER NOT NULL,state TEXT NOT NULL,grant TEXT);
            CREATE INDEX IF NOT EXISTS cloud_owner ON uploads(owner)")?;
        Ok(Self(db))
    }
    pub fn sites(&self, owner: &str) -> Result<Vec<Site>> {
        let mut q = self.0.prepare(
            "SELECT id,base,login,slot FROM sites WHERE owner=? ORDER BY used DESC,rowid DESC",
        )?;
        q.query_map([owner], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .map(|r| {
            let (id, base, login, slot) = r?;
            Ok(Site {
                id: id.parse()?,
                base,
                login,
                slot: slot.parse()?,
            })
        })
        .collect()
    }
    pub fn save_site(&self, owner: &str, site: &Site) -> Result<()> {
        self.0.execute("INSERT INTO sites VALUES(?,?,?,?,?,unixepoch()) ON CONFLICT(owner,base,login) DO UPDATE SET slot=excluded.slot,used=excluded.used",params![site.id.to_string(),owner,site.base,site.login,site.slot.to_string()])?;
        Ok(())
    }
    pub fn insert(&self, owner: &str, a: &Asset, path: &Path) -> Result<()> {
        self.0.execute(
            "INSERT INTO uploads VALUES(?,?,?,?,?,?,?,?,?,'pending',NULL)",
            params![
                a.reference.id.to_string(),
                owner,
                a.draft.to_string(),
                a.site.to_string(),
                a.reference.name,
                path.as_os_str().as_bytes(),
                serde_json::to_string(&a.stamp)?,
                a.expires,
                a.protected
            ],
        )?;
        Ok(())
    }
    pub fn assets(&self, owner: &str) -> Result<Vec<Asset>> {
        let mut q=self.0.prepare("SELECT id,draft,site,name,path,stamp,expires,protected,state,grant FROM uploads WHERE owner=? ORDER BY rowid DESC")?;
        let mut rows = q.query([owner])?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            let stamp: [i64; 4] = serde_json::from_str(&r.get::<_, String>(5)?)?;
            out.push(Asset {
                reference: Reference {
                    id: r.get::<_, String>(0)?.parse()?,
                    name: r.get(3)?,
                    size: stamp[0].try_into()?,
                },
                draft: r.get::<_, String>(1)?.parse()?,
                site: r.get::<_, String>(2)?.parse()?,
                path: r.get(4)?,
                stamp,
                expires: r.get(6)?,
                protected: r.get(7)?,
                state: r.get(8)?,
                grant: r
                    .get::<_, Option<String>>(9)?
                    .map(|g| serde_json::from_str(&g))
                    .transpose()?,
            });
        }
        Ok(out)
    }
    pub fn state(&self, owner: &str, id: Uuid, state: &str, grant: Option<&Grant>) -> Result<()> {
        ensure!(
            self.0.execute(
                "UPDATE uploads SET state=?,grant=? WHERE id=? AND owner=?",
                params![
                    state,
                    grant.map(serde_json::to_string).transpose()?,
                    id.to_string(),
                    owner
                ]
            )? == 1,
            "Unknown cloud attachment"
        );
        Ok(())
    }
    pub fn submit_seals(&self, owner: &str, draft: Uuid, refs: &[Reference]) -> Result<Vec<Seal>> {
        let assets = self.assets(owner)?;
        refs.iter()
            .map(|reference| {
                let a = assets
                    .iter()
                    .find(|a| &a.reference == reference && a.draft == draft)
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "Cloud attachment is unavailable on this device: {}",
                            reference.name
                        )
                    })?;
                ensure!(
                    a.state == "ready",
                    "Complete or remove the cloud attachment before sending: {}",
                    reference.name
                );
                let grant = a
                    .grant
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("Missing verified link"))?;
                ensure!(
                    chrono::NaiveDate::parse_from_str(&grant.expires, "%Y-%m-%d")?
                        > chrono::Local::now().date_naive(),
                    "The cloud share has expired"
                );
                Ok(Seal {
                    id: reference.id,
                    name: reference.name.clone(),
                    grant,
                })
            })
            .collect()
    }
}
