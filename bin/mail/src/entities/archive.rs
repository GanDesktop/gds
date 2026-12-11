//! Local-only mail has its own database. Received cache eviction and account removal never own these originals.
use anyhow::{Context, Result, ensure};
use mailparse::MailHeaderMap;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, blob::ZeroBlob, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Seek, Write},
    path::Path,
    time::Duration,
};
use uuid::Uuid;

pub(crate) mod mbox;
mod migration;
mod snapshot;
pub(crate) mod transfer;

const APPLICATION: i32 = 1195658561;

pub(crate) fn open() -> Result<Archive> {
    Archive::open(&crate::shared::data::archive_path()?)
}

pub(crate) struct Archive(Connection);
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Folder {
    pub id: String,
    pub name: String,
    pub messages: i64,
    pub bytes: i64,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Letter {
    pub id: String,
    pub subject: String,
    pub sender: String,
    pub date: String,
    pub source: String,
    pub bytes: i64,
    pub hash: String,
    pub from_server: bool,
    #[serde(skip)]
    pub from_pop3: bool,
}
#[derive(Debug, Serialize)]
pub(crate) struct Stored {
    pub id: String,
    pub duplicate: bool,
}

impl Archive {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let mut cx = Connection::open(path)?;
        cx.busy_timeout(Duration::from_secs(10))?;
        cx.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;
        let tx = cx.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i32 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == 0 {
            ensure!(
                tx.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table'",
                    [],
                    |r| r.get::<_, i64>(0)
                )? == 0,
                "Unrecognized local mail database"
            );
            tx.execute_batch(include_str!("archive/schema.sql"))?;
        }
        ensure!(
            tx.query_row("PRAGMA application_id", [], |r| r.get::<_, i32>(0))? == APPLICATION
                && version <= 1,
            "Unsupported local mail database"
        );
        tx.commit()?;
        Ok(Self(cx))
    }

    pub(crate) fn create(&self, name: &str) -> Result<String> {
        let name = name.trim();
        ensure!(
            !name.is_empty() && !name.chars().any(char::is_control),
            "Enter a folder name"
        );
        let id = Uuid::new_v4().to_string();
        self.0
            .execute("INSERT INTO folders VALUES(?,?)", params![id, name])?;
        Ok(id)
    }

    pub(crate) fn folders(&self) -> Result<Vec<Folder>> {
        let mut query = self.0.prepare(
            "SELECT f.id, f.name, count(l.id), coalesce(sum(o.size),0)
             FROM folders f LEFT JOIN letters l ON l.folder=f.id
             LEFT JOIN objects o ON l.hash=o.hash
             GROUP BY f.id ORDER BY f.name COLLATE NOCASE",
        )?;
        let folders = query.query_map([], |row| {
            Ok(Folder {
                id: row.get(0)?,
                name: row.get(1)?,
                messages: row.get(2)?,
                bytes: row.get(3)?,
            })
        })?;
        Ok(folders.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn letters(&self, folder: &str, offset: usize, limit: usize) -> Result<Vec<Letter>> {
        self.require_folder(folder)?;
        let mut query = self.0.prepare(
            "SELECT l.id,o.subject,o.sender,o.date,l.source,o.size,l.hash,l.remote
             FROM letters l JOIN objects o USING(hash)
             WHERE l.folder=? ORDER BY l.rowid DESC LIMIT ? OFFSET ?",
        )?;
        let letters = query.query_map(
            params![folder, i64::try_from(limit)?, i64::try_from(offset)?],
            |row| {
                let remote: Option<String> = row.get(7)?;
                let from_pop3 = remote.as_deref().is_some_and(|key| {
                    serde_json::from_str::<(String, Uuid, String)>(key)
                        .is_ok_and(|(protocol, _, _)| protocol == "POP3")
                });
                Ok(Letter {
                    id: row.get(0)?,
                    subject: row.get(1)?,
                    sender: row.get(2)?,
                    date: row.get(3)?,
                    source: row.get(4)?,
                    bytes: row.get(5)?,
                    hash: row.get(6)?,
                    from_server: remote.is_some(),
                    from_pop3,
                })
            },
        )?;
        Ok(letters.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn require_folder(&self, folder: &str) -> Result<()> {
        ensure!(
            self.0.query_row(
                "SELECT EXISTS(SELECT 1 FROM folders WHERE id=?)",
                [folder],
                |r| r.get::<_, bool>(0)
            )?,
            "Unknown local folder"
        );
        Ok(())
    }

    pub(crate) fn remote_copy(&self, folder: &str, remote: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row(
                "SELECT id FROM letters WHERE folder=? AND remote=?",
                params![folder, remote],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Validate and fingerprint without loading an entire attachment into memory.
    pub(crate) fn put(
        &mut self,
        folder: &str,
        raw: &mut (impl Read + Seek),
        source: &str,
        remote: Option<&str>,
        running: &impl Fn() -> bool,
    ) -> Result<Stored> {
        self.put_expected(folder, raw, source, remote, None, running)
    }

    pub(crate) fn put_expected(
        &mut self,
        folder: &str,
        raw: &mut (impl Read + Seek),
        source: &str,
        remote: Option<&str>,
        expected_hash: Option<&str>,
        running: &impl Fn() -> bool,
    ) -> Result<Stored> {
        raw.rewind()?;
        let mut prefix = Vec::new();
        raw.take(128 * 1024).read_to_end(&mut prefix)?;
        let headers = eml_headers(&prefix)?;
        raw.rewind()?;
        let (size, hash) = stream(&mut *raw, &mut std::io::sink(), running)?;
        ensure!(
            expected_hash.is_none_or(|h| h == hash),
            "Message changed since preview"
        );
        let size = i32::try_from(size).context("Message exceeds SQLite's single object limit")?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found = if let Some(remote) = remote {
            tx.query_row(
                "SELECT id,hash FROM letters WHERE folder=? AND remote=?",
                params![folder, remote],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
        } else {
            tx.query_row(
                "SELECT id,hash FROM letters WHERE folder=? AND hash=? LIMIT 1",
                params![folder, hash],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
        };
        if let Some((id, h)) = found {
            ensure!(h == hash, "Source message changed since it was archived");
            return Ok(Stored {
                id,
                duplicate: true,
            });
        }
        let inserted=tx.execute("INSERT INTO objects(hash,raw,size,sender,subject,date) VALUES(?,?,?,?,?,?) ON CONFLICT(hash) DO NOTHING",params![hash,ZeroBlob(size),size,
            headers.get_first_value("From").unwrap_or_default(),headers.get_first_value("Subject").unwrap_or_default(),headers.get_first_value("Date").unwrap_or_default()])?;
        if inserted == 1 {
            raw.rewind()?;
            let mut blob = tx.blob_open(
                rusqlite::MAIN_DB,
                "objects",
                "raw",
                tx.last_insert_rowid(),
                false,
            )?;
            let (written, verified) = stream(raw, &mut blob, running)?;
            ensure!(
                written == size as u64 && verified == hash,
                "Source file changed during import"
            );
            blob.close()?;
        }
        let id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO letters(id,folder,hash,source,remote) VALUES(?,?,?,?,?)",
            params![id, folder, hash, source, remote],
        )?;
        tx.commit()?;
        Ok(Stored {
            id,
            duplicate: false,
        })
    }

    pub(crate) fn raw(&self, id: &str) -> Result<rusqlite::blob::Blob<'_>> {
        let row = self
            .0
            .query_row(
                "SELECT o.rowid FROM objects o JOIN letters l USING(hash) WHERE l.id=?",
                [id],
                |r| r.get(0),
            )
            .context("Local message is unavailable")?;
        Ok(self
            .0
            .blob_open(rusqlite::MAIN_DB, "objects", "raw", row, true)?)
    }
}

pub(crate) fn eml_headers(prefix: &[u8]) -> Result<Vec<mailparse::MailHeader<'_>>> {
    let first = prefix.split(|&b| b == b'\n').next().unwrap_or_default();
    ensure!(
        first
            .iter()
            .position(|&b| b == b':')
            .is_some_and(|n| n > 0 && first[..n].iter().all(|&b| (33..=126).contains(&b))),
        "Message has no valid MIME header"
    );
    let (headers, _) = mailparse::parse_headers(prefix).context("Invalid EML headers")?;
    ensure!(!headers.is_empty(), "Message has no EML headers");
    Ok(headers)
}
pub(crate) fn stream(
    mut input: impl Read,
    mut output: impl Write,
    running: &impl Fn() -> bool,
) -> Result<(u64, String)> {
    let mut buf = [0; 64 * 1024];
    let mut hasher = Sha256::new();
    let mut size = 0;
    loop {
        ensure!(running(), "Transfer cancelled");
        let len = input.read(&mut buf)?;
        if len == 0 {
            break;
        }
        output.write_all(&buf[..len])?;
        hasher.update(&buf[..len]);
        size += len as u64;
    }
    Ok((size, format!("{:x}", hasher.finalize())))
}
