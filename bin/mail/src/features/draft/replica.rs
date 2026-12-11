//! Journal IMAP baselines, upload intents and unresolved server copies independently
//! from the locally acknowledged editor record. No SQLite lock spans a network call.
use super::*;
use crate::entities::draft_replica::{
    Base, Bundle, Choice, Conflict, Kind, Local, Reply, Request, Update,
};
use anyhow::Context;
use rusqlite::Transaction;
use std::collections::BTreeMap;

pub(super) fn migrate(db: &mut Connection) -> Result<()> {
    let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    ensure!(
        version <= 1,
        "This draft database was made by a newer application"
    );
    if version == 0 {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS server_drafts(id TEXT PRIMARY KEY, base TEXT, conflict TEXT, choice TEXT, intent TEXT);
        PRAGMA user_version=1;")?;
        tx.commit()?;
    }
    Ok(())
}

#[derive(Debug, Serialize)]
pub(crate) struct Summary {
    pub folder: Option<String>,
    pub errors: Vec<String>,
    pub conflicts: usize,
}
#[derive(Clone, Copy)]
pub(crate) enum Resolution {
    Local,
    Server(usize),
    Both,
}

fn digest(fields: &str) -> String {
    format!("{:x}", Sha256::digest(fields.as_bytes()))
}
fn field_json(db: &Connection, id: Uuid) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT fields FROM drafts WHERE id=?",
            [id.to_string()],
            |r| r.get(0),
        )
        .optional()?)
}
fn bundle(db: &Connection, id: Uuid, serialized: &str) -> Result<Bundle> {
    let fields: Fields = serde_json::from_str(serialized)?;
    let mut blobs = BTreeMap::new();
    for a in &fields.attachments {
        let bytes: Vec<u8> = db.query_row(
            "SELECT bytes FROM snapshots WHERE draft=? AND id=?",
            params![id.to_string(), a.id.to_string()],
            |r| r.get(0),
        )?;
        blobs.insert(a.id, STANDARD.encode(bytes));
    }
    let (plain, html) = fields.alternatives();
    Ok(Bundle {
        fields: serde_json::from_str(serialized)?,
        blobs,
        related: BTreeMap::new(),
        checksums: BTreeMap::new(),
        plain: Some(plain),
        html,
    })
}

fn decoded(content: &Bundle) -> Result<(Fields, BTreeMap<Uuid, Vec<u8>>)> {
    let mut fields: Fields = serde_json::from_value(content.fields.clone())?;
    // An IMAP message cannot select its own SMTP return path or privileged alias.
    fields.identity = None;
    let mut blobs = BTreeMap::new();
    for a in &fields.attachments {
        ensure!(
            !a.name.is_empty() && !a.name.chars().any(char::is_control),
            "Invalid server attachment filename"
        );
        let bytes = STANDARD.decode(
            content
                .blobs
                .get(&a.id)
                .context("Missing server draft attachment")?,
        )?;
        ensure!(
            bytes.len() as u64 == a.size && !blobs.contains_key(&a.id),
            "Invalid server attachment metadata"
        );
        blobs.insert(a.id, bytes);
    }
    if let Some(html) = &content.html {
        let mut images = BTreeMap::new();
        for (name, id) in &content.related {
            if let Some(a) = fields.attachments.iter().find(|a| a.id == *id)
                && blobs
                    .get(id)
                    .and_then(|b| crate::entities::message::raster::inspect(b))
                    .is_some()
            {
                images.insert(name.clone(), (*id, a.name.clone()));
            }
        }
        match crate::entities::rich_body::paste::mail_html(html, &images) {
            Ok(parsed) if !parsed.body.is_empty() => {
                fields.body = parsed.body;
                fields.format = parsed.format;
                for a in &mut fields.attachments {
                    if fields.format.uses(a.id)
                        && let Some(info) = blobs
                            .get(&a.id)
                            .and_then(|b| crate::entities::message::raster::inspect(b))
                    {
                        a.inline = Some(a.id);
                        a.mime = Some(info.mime.into());
                    }
                }
            }
            Err(e) if fields.body.is_empty() => return Err(e),
            _ => {}
        }
    }
    for a in &fields.attachments {
        if let Some(cid) = a.inline {
            ensure!(
                fields.format.uses(cid)
                    && blobs
                        .get(&a.id)
                        .and_then(|b| crate::entities::message::raster::inspect(b))
                        .is_some(),
                "Unreadable inline draft image"
            );
        }
    }
    for span in &fields.format.0 {
        ensure!(
            !span.range.is_empty() && fields.body.get(span.range.clone()).is_some(),
            "Invalid rich text range"
        );
        if let crate::entities::rich_body::Style::Image(id) = span.style {
            ensure!(
                fields.attachments.iter().any(|a| a.inline == Some(id)),
                "Missing CID image"
            );
        }
    }
    Ok((fields, blobs))
}
fn put(tx: &Transaction<'_>, id: Uuid, payload: &Bundle) -> Result<String> {
    let (fields, blobs) = decoded(payload)?;
    let serialized = serde_json::to_string(&fields)?;
    let key = id.to_string();
    tx.execute("INSERT INTO drafts(id,version,fields) VALUES(?1,1,?2) ON CONFLICT(id) DO UPDATE SET version=version+1,fields=excluded.fields",params![key,serialized])?;
    tx.execute("DELETE FROM snapshots WHERE draft=?", [&key])?;
    for (file, blob) in blobs {
        tx.execute(
            "INSERT INTO snapshots VALUES(?,?,?)",
            params![key, file.to_string(), blob],
        )?;
    }
    Ok(digest(&serialized))
}
fn baseline(tx: &Transaction<'_>, id: Uuid, base: &Base) -> Result<()> {
    tx.execute("INSERT INTO server_drafts(id,base) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET base=excluded.base,conflict=NULL,choice=NULL,intent=NULL",
        params![id.to_string(),serde_json::to_string(base)?])?;
    Ok(())
}
fn read_entries(db: &Connection) -> Result<Vec<Entry>> {
    let mut stmt = db.prepare("SELECT id,fields FROM drafts ORDER BY rowid DESC")?;
    let mut out = Vec::new();
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        out.push(Entry {
            id: Uuid::parse_str(&r.get::<_, String>(0)?)?,
            fields: serde_json::from_str(&r.get::<_, String>(1)?)?,
            revision: 0,
        });
    }
    Ok(out)
}

impl Store {
    pub fn protect_server_editor(&self, id: Option<Uuid>) {
        *self.editing.lock().expect("draft editor poisoned") = id;
    }
    pub fn has_server_state(&self) -> Result<bool> {
        Ok(self
            .disk
            .lock()
            .expect("draft store poisoned")
            .db
            .query_row("SELECT EXISTS(SELECT 1 FROM server_drafts)", [], |r| {
                r.get(0)
            })?)
    }
    pub fn server_entries(&self) -> Result<(Vec<Entry>, Vec<Conflict>)> {
        let disk = self.disk.lock().expect("draft store poisoned");
        let entries = read_entries(&disk.db)?;
        let mut stmt = disk
            .db
            .prepare("SELECT conflict FROM server_drafts WHERE conflict IS NOT NULL ORDER BY id")?;
        let mut rows = stmt.query([])?;
        let mut conflicts = Vec::new();
        while let Some(row) = rows.next()? {
            let mut conflict: Conflict = serde_json::from_str(&row.get::<_, String>(0)?)?;
            let mut files = disk
                .db
                .prepare("SELECT id,bytes FROM snapshots WHERE draft=?")?;
            let mut items = files.query([conflict.id.to_string()])?;
            while let Some(file) = items.next()? {
                let id = Uuid::parse_str(&file.get::<_, String>(0)?)?;
                conflict.local_files.insert(
                    id,
                    format!("{:x}", Sha256::digest(file.get_ref(1)?.as_blob()?)),
                );
            }
            for version in &mut conflict.variants {
                version.bundle.blobs.clear();
            }
            conflicts.push(conflict);
        }
        Ok((entries, conflicts))
    }
    fn request(&self, protected: Option<Uuid>) -> Result<Request> {
        let mut disk = self.disk.lock().expect("draft store poisoned");
        let tx = disk
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut source = BTreeMap::new();
        let mut private = Vec::new();
        let mut stmt = tx.prepare("SELECT id FROM drafts UNION SELECT id FROM server_drafts")?;
        let ids = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for key in ids {
            let id = Uuid::parse_str(&key)?;
            let fields = field_json(&tx, id)?;
            if let Some(raw) = &fields
                && serde_json::from_str::<Fields>(raw)?.protection.enabled()
            {
                private.push(id);
                continue;
            }
            let hash = fields.as_deref().map(digest);
            let (base, conflict, choice, intent) = tx
                .query_row(
                    "SELECT base,conflict IS NOT NULL,choice,intent FROM server_drafts WHERE id=?",
                    [&key],
                    |r| {
                        Ok((
                            r.get::<_, Option<String>>(0)?,
                            r.get::<_, bool>(1)?,
                            r.get::<_, Option<String>>(2)?,
                            r.get::<_, Option<String>>(3)?,
                        ))
                    },
                )
                .optional()?
                .unwrap_or_default();
            let base = base.map(|v| serde_json::from_str::<Base>(&v)).transpose()?;
            let choice = choice
                .map(|v| serde_json::from_str::<Choice>(&v))
                .transpose()?;
            let changed = hash.as_ref() != base.as_ref().map(|b| &b.hash) || choice.is_some();
            let content = if changed && let Some(f) = fields.as_deref() {
                Some(bundle(&tx, id, f)?)
            } else {
                None
            };
            if content.is_some() {
                tx.execute("INSERT INTO server_drafts(id,intent) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET intent=excluded.intent",params![key,hash])?;
            }
            source.insert(
                id,
                Local {
                    hash,
                    base,
                    bundle: content,
                    choice,
                    conflict,
                    intent,
                },
            );
        }
        tx.commit()?;
        Ok(Request {
            private,
            local: source,
            protected,
        })
    }
    pub fn server_sync(
        &self,
        protected: Option<Uuid>,
        exchange: impl FnOnce(&Request) -> Result<Reply>,
    ) -> Result<Summary> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&self.lock_path)?;
        lock.lock()?;
        self.drain()?;
        let reply = exchange(&self.request(protected)?)?;
        let mut errors = reply.errors;
        for update in reply.updates {
            if let Err(e) = self.apply_remote(update) {
                errors.push(e.to_string());
            }
        }
        let count = self
            .disk
            .lock()
            .expect("draft store poisoned")
            .db
            .query_row(
                "SELECT count(*) FROM server_drafts WHERE conflict IS NOT NULL",
                [],
                |r| r.get::<_, i64>(0),
            )?;
        Ok(Summary {
            folder: reply.folder,
            errors,
            conflicts: usize::try_from(count)?,
        })
    }
    fn apply_remote(&self, mut update: Update) -> Result<()> {
        let mut disk = self.disk.lock().expect("draft store poisoned");
        let id = update.id;
        let last_saved = disk.versions.get(&id).map(|v| v.0).unwrap_or_default();
        let unsaved = self
            .pending
            .lock()
            .expect("draft queue poisoned")
            .edits
            .get(&id)
            .is_some_and(|v| *v > last_saved);
        let active = *self.editing.lock().expect("draft editor poisoned") == Some(id);
        let tx = disk
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = field_json(&tx, id)?.as_deref().map(digest);
        let changed = current != update.observed;
        // Preserve typing that reached the durable store during the IMAP operation.
        if (changed || unsaved || active && current.is_some())
            && matches!(update.kind, Kind::Adopt | Kind::Gone)
        {
            if let (Some(head), Some(bundle)) = (update.head.take(), update.bundle.take()) {
                update
                    .variants
                    .push(crate::entities::draft_replica::Variant { head, bundle });
            }
            update.kind = Kind::Conflict;
        }
        match update.kind {
            Kind::Base => {
                if let Some(hash) = update.observed {
                    baseline(
                        &tx,
                        id,
                        &Base {
                            head: update.head.context("Missing draft version")?,
                            hash,
                        },
                    )?;
                }
            }
            Kind::Adopt => {
                let hash = put(
                    &tx,
                    id,
                    &update.bundle.context("Missing server draft contents")?,
                )?;
                baseline(
                    &tx,
                    id,
                    &Base {
                        head: update.head.context("Missing draft version")?,
                        hash,
                    },
                )?;
            }
            Kind::Gone => {
                tx.execute("DELETE FROM drafts WHERE id=?", [id.to_string()])?;
                tx.execute("DELETE FROM server_drafts WHERE id=?", [id.to_string()])?;
            }
            Kind::Conflict => {
                for variant in &mut update.variants {
                    let (fields, bytes) = decoded(&variant.bundle)?;
                    variant.bundle.checksums = bytes
                        .iter()
                        .map(|(id, b)| (*id, format!("{:x}", Sha256::digest(b))))
                        .collect();
                    variant.bundle.fields = serde_json::to_value(fields)?;
                    variant.bundle.html = None;
                    variant.bundle.related.clear();
                }
                let conflict = Conflict {
                    local_files: BTreeMap::new(),
                    id,
                    variants: update.variants,
                };
                tx.execute("INSERT INTO server_drafts(id,conflict) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET conflict=excluded.conflict,choice=NULL",
                    params![id.to_string(),serde_json::to_string(&conflict)?])?;
            }
        }
        let version = tx
            .query_row(
                "SELECT version FROM drafts WHERE id=?",
                [id.to_string()],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or_default();
        tx.commit()?;
        disk.versions.entry(id).or_default().1 = version;
        Ok(())
    }
    pub fn comparison_tag(
        id: Uuid,
        fields: Option<&Fields>,
        conflict: &Conflict,
    ) -> Result<String> {
        let heads: Vec<_> = conflict.variants.iter().map(|v| &v.head).collect();
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(id, fields, heads))?)
        ))
    }
    pub fn resolve_server(
        &self,
        id: Uuid,
        selection: Resolution,
        expected: Option<&str>,
    ) -> Result<()> {
        self.drain()?;
        let mut disk = self.disk.lock().expect("draft store poisoned");
        let tx = disk
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let saved: String = tx
            .query_row(
                "SELECT conflict FROM server_drafts WHERE id=? AND conflict IS NOT NULL",
                [id.to_string()],
                |r| r.get(0),
            )
            .context("This conflict has changed. Compare the versions again.")?;
        let conflict: Conflict = serde_json::from_str(&saved)?;
        if let Some(expected) = expected {
            let fields = field_json(&tx, id)?
                .map(|s| serde_json::from_str::<Fields>(&s))
                .transpose()?;
            ensure!(
                Self::comparison_tag(id, fields.as_ref(), &conflict)? == expected,
                "The compared versions changed. Reopen the comparison before choosing."
            );
        }
        let all_heads = conflict.variants.iter().map(|v| v.head.clone()).collect();
        let mut touched = vec![id];
        let mut preferred = None;
        if matches!(selection, Resolution::Both) {
            // Before authorizing any deletion, store each server version under an
            // independent draft ID in the same transaction, including its bytes.
            let own_token = field_json(&tx, id)?.map(|s| {
                format!(
                    "{:x}",
                    Sha256::digest(format!("{id}:{}", digest(&s)).as_bytes())
                )
            });
            let local = field_json(&tx, id)?
                .map(|raw| serde_json::from_str::<Fields>(&raw))
                .transpose()?
                .map(|mut f| {
                    f.identity = None;
                    serde_json::to_value(f)
                })
                .transpose()?;
            for variant in &conflict.variants {
                let (fields, _) = decoded(&variant.bundle)?;
                if own_token.as_ref() == Some(&variant.head.version)
                    || local.as_ref() == Some(&serde_json::to_value(fields)?)
                {
                    continue;
                }
                let fork = Uuid::new_v4();
                put(&tx, fork, &variant.bundle)?;
                touched.push(fork);
            }
        }
        if let Resolution::Server(idx) = selection {
            if conflict.variants.is_empty() {
                tx.execute("DELETE FROM drafts WHERE id=?", [id.to_string()])?;
            } else {
                let variant = conflict
                    .variants
                    .get(idx)
                    .context("Unknown server draft version")?;
                preferred = Some((variant.head.clone(), put(&tx, id, &variant.bundle)?));
            }
        }
        tx.execute(
            "UPDATE server_drafts SET choice=?2,conflict=NULL WHERE id=?1",
            params![
                id.to_string(),
                serde_json::to_string(&Choice {
                    heads: all_heads,
                    preferred
                })?
            ],
        )?;
        let mut versions = Vec::new();
        for key in touched {
            versions.push((
                key,
                tx.query_row(
                    "SELECT version FROM drafts WHERE id=?",
                    [key.to_string()],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
                .unwrap_or_default(),
            ));
        }
        tx.commit()?;
        for (key, ver) in versions {
            disk.versions.entry(key).or_default().1 = ver;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
