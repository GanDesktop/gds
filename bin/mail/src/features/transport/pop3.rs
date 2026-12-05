//! Manually receive into local folders. A confirmed deletion only concerns UIDLs in its preview.
mod session;
use self::session::{Item, Session};
use crate::{
    entities::accounts::credentials::pop3 as secrets,
    entities::{
        archive::Archive,
        pop3::{Candidate, Preview, Settings, Source, Store},
    },
    features::archive,
    shared::data::data_dir,
};
use anyhow::{Context, Result, ensure};
use mailparse::MailHeaderMap;
use serde::Serialize;
use std::{
    fs::{File, OpenOptions},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

fn open() -> Result<Store> {
    Store::open(&data_dir()?)
}
fn lock(id: Uuid) -> Result<File> {
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(data_dir()?.join(format!("pop3-{id}.lock")))?;
    f.lock()?;
    // A process killed during RETR can leave a private spool. The lock excludes live writers.
    let directory = staging(id)?;
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && entry.file_name().as_encoded_bytes().starts_with(b"retr-")
        {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(f)
}
fn staging(id: Uuid) -> Result<std::path::PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let path = data_dir()?.join("pop3-transfers").join(id.to_string());
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&path)?;
    Ok(path)
}
fn cleanup(db: &Store, id: Uuid) -> Result<()> {
    for v in db.retired(id)? {
        secrets::erase(id, &v)?;
        db.cleared(id, &v)?;
    }
    Ok(())
}
pub(crate) fn list() -> Result<Vec<Source>> {
    open()?.sources()
}
pub(crate) fn source(id: Uuid) -> Result<Source> {
    open()?.source(id)
}
pub(crate) fn save(
    previous: Option<&Source>,
    mut settings: Settings,
    password: String,
) -> Result<Source> {
    settings.normalize()?;
    ensure!(
        !password.chars().any(|c| matches!(c, '\0' | '\r' | '\n')),
        "Invalid POP3 password"
    );
    if let Some(p) = previous {
        ensure!(
            p.settings.endpoint == settings.endpoint,
            "Add a separate POP3 account for a different server or login"
        );
    } else {
        ensure!(!password.is_empty(), "Enter the POP3 password");
    }
    let id = previous.map_or_else(Uuid::new_v4, |p| p.id);
    let _lock = lock(id)?;
    let mut db = open()?;
    cleanup(&db, id)?;
    let current = Source {
        id,
        settings,
        revision: previous.map_or(1, |p| p.revision + 1),
        folder: previous
            .map(|p| p.folder.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string()),
        credential: previous
            .filter(|_| password.is_empty())
            .map_or_else(Uuid::new_v4, |p| p.credential),
    };
    if !password.is_empty() {
        db.stage(id, current.credential)?;
        secrets::put(id, current.credential, &current.settings.name, &password)?;
    }
    if let Err(e) = db.save(&current, previous) {
        cleanup(&db, id)?;
        return Err(e);
    }
    cleanup(&db, id)?;
    Ok(current)
}
pub(crate) fn remove(id: Uuid) -> Result<()> {
    let _lock = lock(id)?;
    let mut db = open()?;
    if let Some(current) = db.sources()?.into_iter().find(|x| x.id == id) {
        db.remove(&current)?;
    }
    cleanup(&db, id)
}
fn now() -> Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_secs()
        .try_into()?)
}
fn remote(id: Uuid, uidl: &str) -> Result<String> {
    Ok(serde_json::to_string(&("POP3", id, uidl))?)
}
struct Receive {
    source: Source,
    store: Store,
    archive: Archive,
    session: Session,
    _lock: File,
}
impl Receive {
    fn open(id: Uuid) -> Result<Self> {
        let lock = lock(id)?;
        let store = open()?;
        let source = store.source(id)?;
        let session = Session::open(&source, secrets::read(id, source.credential)?)?;
        let archive = archive::open()?;
        Ok(Self {
            source,
            store,
            archive,
            session,
            _lock: lock,
        })
    }
    fn receipt(&self, item: &Item) -> Result<Option<Candidate>> {
        let Some((id, row)) = self.store.receipt(self.source.id, &item.uidl)? else {
            return Ok(None);
        };
        if self
            .archive
            .remote_copy(&self.source.folder, &remote(self.source.id, &item.uidl)?)?
            .as_ref()
            != Some(&id)
        {
            return Ok(None);
        }
        ensure!(
            item.bytes == row.bytes,
            "The server reused a UIDL with a different size. No changes were made for that message"
        );
        Ok(Some(row))
    }
    fn archive(&mut self, item: &Item, now: i64) -> Result<bool> {
        let id = self.source.id;
        let key = remote(id, &item.uidl)?;
        let existing = self.archive.remote_copy(&self.source.folder, &key)?;
        let downloaded = existing.is_none();
        let letter = if let Some(existing) = existing {
            existing
        } else {
            ensure!(
                item.bytes <= i32::MAX as u64,
                "POP3 original exceeds the archive storage limit"
            );
            let mut spool = tempfile::Builder::new()
                .prefix("retr-")
                .tempfile_in(staging(id)?)?;
            self.session.download(&item.uidl, spool.path())?;
            self.archive
                .put(
                    &self.source.folder,
                    spool.as_file_mut(),
                    &format!("UIDL {}", item.uidl),
                    Some(&key),
                    &|| true,
                )?
                .id
        };
        let mut prefix = Vec::new();
        self.archive
            .raw(&letter)?
            .take(128 * 1024)
            .read_to_end(&mut prefix)?;
        let subject = crate::entities::archive::eml_headers(&prefix)?
            .get_first_value("Subject")
            .unwrap_or_default();
        self.store
            .record(id, &item.uidl, &letter, &subject, item.bytes, now)?;
        Ok(downloaded)
    }
    fn candidates(&self) -> Result<Vec<Candidate>> {
        let mut rows = vec![];
        if let Some(days) = self.source.settings.keep_days {
            let cutoff = now()? - i64::from(days) * 86400;
            for item in &self.session.items {
                if let Some(row) = self.receipt(item)?
                    && row.archived_at <= cutoff
                {
                    rows.push(row);
                }
            }
        }
        Ok(rows)
    }
}
#[derive(Debug, Serialize)]
pub(crate) struct Received {
    pub downloaded: usize,
    pub present: usize,
    pub pending: usize,
    pub folder: String,
}
fn ensure_folder(archive: &Archive, source: &Source) -> Result<()> {
    if !archive.folders()?.iter().any(|f| f.id == source.folder) {
        archive.migration_folder(
            &source.folder,
            &format!(
                "{} · POP3 {}",
                source.settings.name,
                &source.id.to_string()[..8]
            ),
            false,
        )?;
    }
    Ok(())
}
pub(crate) fn destination(id: Uuid) -> Result<String> {
    let _lock = lock(id)?;
    let source = open()?.source(id)?;
    ensure_folder(&archive::open()?, &source)?;
    Ok(source.folder)
}
pub(crate) fn sync(id: Uuid) -> Result<Received> {
    let mut task = Receive::open(id)?;
    ensure_folder(&task.archive, &task.source)?;
    let items = std::mem::take(&mut task.session.items);
    let mut report = Received {
        downloaded: 0,
        present: 0,
        pending: 0,
        folder: task.source.folder.clone(),
    };
    let mut selection = Vec::new();
    for item in items.into_iter().rev() {
        if task.receipt(&item)?.is_some() {
            report.present += 1;
        } else if selection.len() < usize::from(task.source.settings.window) {
            selection.push(item);
        } else {
            report.pending += 1;
        }
    }
    let now = now()?;
    for item in selection.iter().rev() {
        if task.archive(item, now)? {
            report.downloaded += 1;
        } else {
            report.present += 1;
        }
    }
    task.session.quit()?;
    Ok(report)
}
pub(crate) fn preview(id: Uuid) -> Result<Preview> {
    let mut task = Receive::open(id)?;
    let plan = Preview {
        source: id,
        revision: task.source.revision,
        token: Uuid::new_v4(),
        rows: task.candidates()?,
    };
    task.session.quit()?;
    task.store.preview(&plan)?;
    Ok(plan)
}
pub(crate) fn apply(id: Uuid, token: Uuid) -> Result<usize> {
    let mut task = Receive::open(id)?;
    let plan = task.store.reviewed(id, token)?;
    ensure!(
        plan.revision == task.source.revision,
        "POP3 settings changed. Preview again"
    );
    let current = task
        .candidates()?
        .into_iter()
        .map(|row| (row.uidl.clone(), row))
        .collect::<std::collections::HashMap<_, _>>();
    for row in &plan.rows {
        let still = current
            .get(&row.uidl)
            .context("The reviewed POP3 messages changed. Preview again")?;
        ensure!(
            row.bytes == still.bytes && row.archived_at == still.archived_at,
            "The reviewed local copy changed. Preview again"
        );
    }
    task.store.consume(id, token)?;
    let uidls = plan
        .rows
        .iter()
        .map(|r| r.uidl.as_str())
        .collect::<Vec<_>>();
    if uidls.is_empty() {
        task.session.quit()?;
    } else {
        task.session.delete(&uidls)?;
    }
    Ok(uidls.len())
}
