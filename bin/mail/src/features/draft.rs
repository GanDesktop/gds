//! Account-scoped draft records and their immutable attachment bytes.
pub(crate) mod checkpoints;
pub(crate) mod replica;
mod scope;
pub(crate) mod text;

use crate::entities::attachment::{Attachment, OutgoingAttachment, ThreadHeaders};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use gds::persistence::File;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use uuid::Uuid;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Fields {
    #[serde(skip_serializing_if = "crate::entities::protection::Protection::is_default")]
    pub protection: crate::entities::protection::Protection,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_hint: Option<String>,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
    #[serde(
        default,
        skip_serializing_if = "crate::entities::rich_body::Format::is_empty"
    )]
    pub format: crate::entities::rich_body::Format,
    pub attachments: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clouds: Vec<crate::entities::cloud::Reference>,
    pub thread: ThreadHeaders,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity: Option<crate::entities::identity::Identity>,
}
impl Fields {
    pub fn delivery_identity(
        &self,
        identities: &[crate::entities::identity::Identity],
        default: Option<&str>,
    ) -> Result<Option<crate::entities::identity::Identity>> {
        if self.identity.is_some() || self.sender_hint.is_none() {
            return Ok(self.identity.clone());
        }
        let address = self.sender_hint.as_deref().unwrap_or_default();
        let matches = |from: &str| {
            crate::entities::identity::mailbox(from).is_ok_and(|v| v.eq_ignore_ascii_case(address))
        };
        if let Some(item) = identities.iter().find(|i| matches(&i.from)) {
            return Ok(Some(item.clone()));
        }
        ensure!(
            default.is_some_and(matches),
            "Choose a configured sender identity before sending this server draft"
        );
        Ok(None)
    }
    pub fn alternatives(&self) -> (String, Option<String>) {
        if self.format.is_empty() {
            (self.body.clone(), None)
        } else {
            let (plain, html) = self.format.alternatives(&self.body);
            (plain, Some(html))
        }
    }

    pub fn is_empty(&self) -> bool {
        self.to.is_empty()
            && self.cc.is_empty()
            && self.bcc.is_empty()
            && self.subject.is_empty()
            && self.body.is_empty()
            && self.attachments.is_empty()
            && self.clouds.is_empty()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub id: Uuid,
    pub fields: Fields,
    pub revision: u64,
}

struct Disk {
    db: Connection,
    // The two counters are independent: one tracks local edit ordering, the other
    // detects writes from another process to this particular draft.
    versions: HashMap<Uuid, (u64, i64)>,
}

#[derive(Default)]
struct Pending {
    latest: HashMap<Uuid, Entry>,
    edits: HashMap<Uuid, u64>,
    writing: bool,
}

pub(crate) struct Store {
    editing: Mutex<Option<Uuid>>,
    lock_path: std::path::PathBuf,
    disk: Mutex<Disk>,
    pending: Mutex<Pending>,
    writer: Mutex<()>,
}

impl Store {
    pub fn open(
        data_dir: &Path,
        imap: Option<&str>,
        smtp: Option<&str>,
    ) -> Result<(Self, Vec<Entry>)> {
        let path = Self::path(data_dir, imap, smtp)?;
        let db = Self::database(&path)?;
        Self::load(&path, db)
    }

    fn path(data_dir: &Path, imap: Option<&str>, smtp: Option<&str>) -> Result<PathBuf> {
        let key = format!("{:x}", Sha256::digest(serde_json::to_vec(&(imap, smtp))?));
        Ok(data_dir.join("drafts").join(format!("{key}.sqlite3")))
    }

    fn database(path: &Path) -> Result<Connection> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path.parent().context("Missing draft directory")?)?;
        let mut db = crate::shared::data::open_private_database(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "foreign_keys", true)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS drafts(id TEXT PRIMARY KEY, version INTEGER NOT NULL, fields TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS snapshots(draft TEXT NOT NULL REFERENCES drafts(id) ON DELETE CASCADE, id TEXT NOT NULL, bytes BLOB NOT NULL, PRIMARY KEY(draft,id));
            CREATE TEMP TABLE IF NOT EXISTS acknowledged(draft TEXT NOT NULL, id TEXT NOT NULL, bytes BLOB NOT NULL, PRIMARY KEY(draft,id));
            CREATE TABLE IF NOT EXISTS legacy_imports(digest TEXT PRIMARY KEY);")?;
        replica::migrate(&mut db)?;
        let old = File::new(path.with_extension("json"));
        let legacy = old.read()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(bytes) = &legacy
            && let Some(fields) = serde_json::from_slice::<Option<Fields>>(bytes)
                .context("Read previous compose draft")?
            && !fields.is_empty()
            && tx.execute(
                "INSERT OR IGNORE INTO legacy_imports VALUES(?1)",
                [format!("{:x}", Sha256::digest(bytes))],
            )? == 1
        {
            tx.execute(
                "INSERT INTO drafts VALUES(?1,1,?2)",
                params![Uuid::new_v4().to_string(), serde_json::to_string(&fields)?],
            )?;
        }
        tx.commit()?;
        if let Some(bytes) = legacy.as_deref()
            && bytes != b"null"
            && old.read()?.as_deref() == Some(bytes)
            && let Err(error) = old.write(Some(bytes), b"null")
            && old.read()?.as_deref() == Some(bytes)
        {
            return Err(error.into());
        }
        Ok(db)
    }

    fn load(path: &Path, db: Connection) -> Result<(Self, Vec<Entry>)> {
        let mut entries = Vec::new();
        let mut versions = HashMap::new();
        {
            let mut query =
                db.prepare("SELECT id,version,fields FROM drafts ORDER BY rowid DESC")?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                let id = Uuid::parse_str(&row.get::<_, String>(0)?)?;
                versions.insert(id, (0, row.get(1)?));
                entries.push(Entry {
                    id,
                    revision: 0,
                    fields: serde_json::from_str(&row.get::<_, String>(2)?)?,
                });
            }
        }
        Ok((
            Self {
                editing: Mutex::default(),
                lock_path: path.with_extension("sync-lock"),
                disk: Mutex::new(Disk { db, versions }),
                pending: Mutex::default(),
                writer: Mutex::default(),
            },
            entries,
        ))
    }

    pub fn queue(&self, entry: Entry) -> bool {
        let mut pending = self.pending.lock().expect("draft queue poisoned");
        pending.edits.insert(entry.id, entry.revision);
        pending.latest.insert(entry.id, entry);
        !std::mem::replace(&mut pending.writing, true)
    }

    pub fn drain(&self) -> Result<()> {
        // A close or logout waits for a writer that already took the pending batch.
        let _writer = self.writer.lock().expect("draft writer poisoned");
        let mut failed = HashMap::new();
        loop {
            let batch = {
                let mut pending = self.pending.lock().expect("draft queue poisoned");
                if pending.latest.is_empty() {
                    pending.writing = false;
                    let mut error = None;
                    for (id, (entry, failure)) in failed {
                        pending.latest.insert(id, entry);
                        error.get_or_insert(failure);
                    }
                    return error.map_or(Ok(()), Err);
                }
                std::mem::take(&mut pending.latest)
            };
            for (id, entry) in batch {
                match self.save(&entry) {
                    Ok(()) => {
                        failed.remove(&id);
                    }
                    Err(error) => {
                        failed.insert(id, (entry, error));
                    }
                }
            }
        }
    }

    pub fn save(&self, entry: &Entry) -> Result<()> {
        let mut disk = self.disk.lock().expect("draft store poisoned");
        let (local, expected) = disk.versions.get(&entry.id).copied().unwrap_or_default();
        if entry.revision <= local {
            return Ok(());
        }
        let tx = disk
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let key = entry.id.to_string();
        let actual = tx
            .query_row("SELECT version FROM drafts WHERE id=?1", [&key], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?
            .unwrap_or_default();
        ensure!(
            actual == expected,
            "This draft was changed in another window. Reopen it before editing."
        );
        let next = if entry.fields.is_empty() {
            tx.execute("DELETE FROM drafts WHERE id=?1", [&key])?;
            0
        } else {
            tx.execute("INSERT INTO drafts VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET version=excluded.version, fields=excluded.fields",params![key,expected+1,serde_json::to_string(&entry.fields)?])?;
            let mut snapshot_query = tx.prepare("SELECT id FROM snapshots WHERE draft=?1")?;
            let mut existing = snapshot_query
                .query_map([&key], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<HashSet<_>>>()?;
            drop(snapshot_query);
            for attachment in &entry.fields.attachments {
                let id = attachment.id.to_string();
                if !existing.remove(&id) {
                    if let Some(bytes) = attachment.bytes.as_deref() {
                        tx.execute(
                            "INSERT INTO snapshots VALUES(?1,?2,?3)",
                            params![key, id, bytes],
                        )?;
                    } else {
                        // The SMTP worker can finish immediately before a newly typed edit
                        // reaches the UI acknowledgement. Keep that draft's original files.
                        ensure!(tx.execute("INSERT INTO snapshots SELECT draft,id,bytes FROM acknowledged WHERE draft=?1 AND id=?2",params![key,id])?==1,"This attachment snapshot is unavailable");
                    }
                }
            }
            for id in existing {
                tx.execute(
                    "DELETE FROM snapshots WHERE draft=?1 AND id=?2",
                    params![key, id],
                )?;
            }
            expected + 1
        };
        tx.execute("DELETE FROM acknowledged WHERE draft=?1", [&key])?;
        tx.commit()?;
        disk.versions.insert(entry.id, (entry.revision, next));
        Ok(())
    }

    pub fn snapshot_bytes(&self, id: Uuid, attachment: &Attachment) -> Result<Vec<u8>> {
        if let Some(bytes) = &attachment.bytes {
            return Ok(bytes.to_vec());
        }
        let disk = self.disk.lock().expect("draft store poisoned");
        Ok(disk.db.query_row(
            "SELECT bytes FROM snapshots WHERE draft=?1 AND id=?2",
            params![id.to_string(), attachment.id.to_string()],
            |row| row.get(0),
        )?)
    }

    pub fn attachments(&self, entry: &Entry) -> Result<Vec<OutgoingAttachment>> {
        let disk = self.disk.lock().expect("draft store poisoned");
        let mut query = disk
            .db
            .prepare("SELECT bytes FROM snapshots WHERE draft=?1 AND id=?2")?;
        entry
            .fields
            .attachments
            .iter()
            .map(|a| {
                let content = if let Some(bytes) = &a.bytes {
                    STANDARD.encode(bytes)
                } else {
                    STANDARD.encode(
                        query.query_row(params![entry.id.to_string(), a.id.to_string()], |r| {
                            r.get::<_, Vec<u8>>(0)
                        })?,
                    )
                };
                Ok(OutgoingAttachment {
                    cid: a.inline.map(crate::entities::rich_body::cid),
                    name: a.name.clone(),
                    mime: a.mime.clone(),
                    content,
                })
            })
            .collect()
    }

    pub fn source(id: Uuid, fields: &Fields) -> Result<String> {
        Ok(format!(
            "{id}:{:x}",
            Sha256::digest(serde_json::to_vec(fields)?)
        ))
    }
    /// Startup/reconnect can complete a queued draft after the edit window has closed.
    /// Compare its actual persisted contents before deleting; a new revision is independent.
    pub fn acknowledge_source(&self, source: &str) -> Result<bool> {
        let Some((id, digest)) = source.split_once(':') else {
            return Ok(false);
        };
        let Ok(id) = Uuid::parse_str(id) else {
            // Receipts, meetings and extensions have their own outbox idempotency keys.
            return Ok(false);
        };
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(false);
        }
        let revision = {
            let disk = self.disk.lock().expect("draft store poisoned");
            let stored: Option<String> = disk
                .db
                .query_row(
                    "SELECT fields FROM drafts WHERE id=?",
                    [id.to_string()],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(fields) = stored else {
                return Ok(false);
            };
            if format!("{:x}", Sha256::digest(fields.as_bytes())) != digest {
                return Ok(false);
            }
            let Some((revision, _)) = disk.versions.get(&id) else {
                return Ok(false);
            };
            *revision
        };
        self.sent(id, revision)?;
        Ok(true)
    }
    pub fn sent(&self, id: Uuid, revision: u64) -> Result<()> {
        let mut disk = self.disk.lock().expect("draft store poisoned");
        let Some(&(local, version)) = disk.versions.get(&id) else {
            return Ok(());
        };
        let pending = self.pending.lock().expect("draft queue poisoned");
        let has_newer = pending.edits.get(&id).is_some_and(|r| *r > revision);
        drop(pending);
        if !has_newer && revision == local && version > 0 {
            let tx = disk
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute("INSERT OR REPLACE INTO acknowledged SELECT draft,id,bytes FROM snapshots WHERE draft=?1",[id.to_string()])?;
            ensure!(
                tx.execute(
                    "DELETE FROM drafts WHERE id=?1 AND version=?2",
                    params![id.to_string(), version]
                )? == 1,
                "This draft changed in another window"
            );
            tx.commit()?;
            disk.versions.insert(id, (local, 0));
        }
        Ok(())
    }
    /// The UI has closed the sent version. Temporary copies are automatically removed
    /// when the connection closes if the application exits before acknowledgement.
    pub fn release_sent(&self, id: Uuid) -> Result<()> {
        self.disk
            .lock()
            .expect("draft store poisoned")
            .db
            .execute("DELETE FROM acknowledged WHERE draft=?1", [id.to_string()])?;
        Ok(())
    }
}
#[cfg(test)]
mod tests;
