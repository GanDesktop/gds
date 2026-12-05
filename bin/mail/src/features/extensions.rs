//! A reviewed manifest is snapshotted in the account registry. Every action rechecks grants.
use crate::entities::extensions::{Action, Headers, MAX_MANIFEST, Package, Permission, Preview};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt, path::Path};

#[derive(Clone, Debug, Serialize)]
pub struct Installed {
    pub package: Package,
    pub enabled: bool,
    pub read_headers: bool,
    pub send_mail: bool,
    pub revision: i64,
}
impl Installed {
    pub fn allowed(&self, a: &Action) -> bool {
        self.enabled
            && self.package.compatible()
            && (!a.requires(Permission::ReadHeaders) || self.read_headers)
            && (!a.requires(Permission::SendMail) || self.send_mail)
    }
}
pub fn read_manifest(path: &Path) -> Result<Vec<u8>> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NONBLOCK)
        .open(path)?;
    ensure!(f.metadata()?.is_file(), "Choose a regular JSON file");
    let mut buf = Vec::new();
    f.take((MAX_MANIFEST + 1) as u64).read_to_end(&mut buf)?;
    ensure!(
        buf.len() <= MAX_MANIFEST,
        "Extension manifest exceeds 64 KiB"
    );
    Ok(buf)
}
pub struct Store {
    db: Connection,
    scope: String,
}
impl Store {
    pub fn open(dir: &Path, scope: &str) -> Result<Self> {
        let db = Connection::open(dir.join("extensions.sqlite3"))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS extensions(
            scope TEXT NOT NULL,id TEXT NOT NULL, manifest BLOB NOT NULL,digest TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 0, read_headers INTEGER NOT NULL DEFAULT 0,
            send_mail INTEGER NOT NULL DEFAULT 0,revision INTEGER NOT NULL DEFAULT 1,PRIMARY KEY(scope,id))")?;
        Ok(Self {
            db,
            scope: scope.to_owned(),
        })
    }
    pub fn list(&self) -> Result<Vec<Installed>> {
        let mut q=self.db.prepare("SELECT manifest,enabled,read_headers,send_mail,revision FROM extensions WHERE scope=? ORDER BY id")?;
        let mut rows = q.query([&self.scope])?;
        let mut list = Vec::new();
        while let Some(row) = rows.next()? {
            list.push(Installed {
                package: Package::parse(&row.get::<_, Vec<u8>>(0)?)?,
                enabled: row.get(1)?,
                read_headers: row.get(2)?,
                send_mail: row.get(3)?,
                revision: row.get(4)?,
            })
        }
        Ok(list)
    }
    pub fn install(&self, raw: &[u8]) -> Result<()> {
        let p = Package::parse(raw)?;
        let digest = format!("{:x}", Sha256::digest(raw));
        self.db.execute(
            "INSERT INTO extensions(scope,id,manifest,digest) VALUES(?,?,?,?)
          ON CONFLICT(scope,id) DO UPDATE SET manifest=excluded.manifest,digest=excluded.digest,
          enabled=0,read_headers=0,send_mail=0,revision=revision+1 WHERE digest!=excluded.digest",
            params![self.scope, p.id, raw, digest],
        )?;
        Ok(())
    }
    pub fn change(
        &mut self,
        id: &str,
        revision: i64,
        permission: Option<Permission>,
        value: bool,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = load(&tx, &self.scope, id, revision)?;
        ensure!(
            !value || current.package.compatible(),
            "Incompatible extension API"
        );
        if let Some(p) = permission {
            ensure!(current.package.requests(p), "Permission is not requested");
        }
        let sql = match permission {
            None => "UPDATE extensions SET enabled=?,revision=revision+1 WHERE scope=? AND id=?",
            Some(Permission::ReadHeaders) => {
                "UPDATE extensions SET read_headers=?,revision=revision+1 WHERE scope=? AND id=?"
            }
            Some(Permission::SendMail) => {
                "UPDATE extensions SET send_mail=?,revision=revision+1 WHERE scope=? AND id=?"
            }
        };
        tx.execute(sql, params![value, self.scope, id])?;
        tx.commit()?;
        Ok(())
    }
    pub fn preview(
        &self,
        id: &str,
        rev: i64,
        index: usize,
        selected: Option<&Headers>,
    ) -> Result<Preview> {
        authorized(&self.db, &self.scope, id, rev, index, selected)
    }
    pub fn confirm<T>(
        &mut self,
        id: &str,
        rev: i64,
        index: usize,
        selected: Option<&Headers>,
        reviewed: &Preview,
        enqueue: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let actual = authorized(&tx, &self.scope, id, rev, index, selected)?;
        ensure!(
            matches!(actual, Preview::Mail { .. }) && &actual == reviewed,
            "The message changed. Preview it again"
        );
        let result = enqueue()?;
        tx.commit()?;
        Ok(result)
    }
}
fn load(db: &Connection, scope: &str, id: &str, revision: i64) -> Result<Installed> {
    let stored = db.query_row(
        "SELECT manifest,enabled,read_headers,send_mail,revision FROM extensions WHERE scope=? AND id=?",
        params![scope,id], |row| {
            Ok((
                row.get::<_,Vec<u8>>(0)?, row.get::<_,bool>(1)?,
                row.get::<_,bool>(2)?, row.get::<_,bool>(3)?, row.get::<_,i64>(4)?,
            ))
        },
    ).optional()?.context("Extension is not installed")?;
    let (raw, enabled, read_headers, send_mail, rev) = stored;
    ensure!(
        rev == revision,
        "Extension or permissions changed. Reopen the action"
    );
    Ok(Installed {
        package: Package::parse(&raw)?,
        enabled,
        read_headers,
        send_mail,
        revision: rev,
    })
}
fn authorized(
    db: &Connection,
    scope: &str,
    id: &str,
    rev: i64,
    index: usize,
    selected: Option<&Headers>,
) -> Result<Preview> {
    let current = load(db, scope, id, rev)?;
    let a = current
        .package
        .actions
        .get(index)
        .context("Unknown extension action")?;
    ensure!(
        current.allowed(a),
        "Extension is disabled or the required permission was revoked"
    );
    a.preview(selected)
}
pub fn store(scope: &str) -> Result<Store> {
    Store::open(&crate::shared::data::data_dir()?, scope)
}

#[cfg(test)]
mod tests;
