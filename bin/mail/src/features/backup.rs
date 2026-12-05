//! A versioned, portable profile bundle. Restore is prepared off-line, then installed before
//! any profile stores open. A durable intent and same-filesystem renames cover power loss.
use crate::{entities, shared::data};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Summary {
    pub fingerprint: String,
    pub version: u32,
    pub files: usize,
    pub bytes: u64,
    pub stores: Vec<String>,
}
#[derive(Debug, Serialize)]
pub(crate) struct Prepared {
    pub contents: Summary,
    pub previous_profile: PathBuf,
}
fn worker(action: &str, root: &Path, archive: &Path) -> Result<Summary> {
    let output =
        Command::new(std::env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into()))
            .args(["-I", "-c", include_str!("backup/bundle.py"), action])
            .arg(root)
            .arg(archive)
            .arg(entities::inbox::SCHEMA_VERSION.to_string())
            .output()
            .context("Start the local backup worker")?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

pub(crate) fn create(path: &Path) -> Result<Summary> {
    worker("create", &data::data_dir()?, path)
}
pub(crate) fn inspect(path: &Path) -> Result<Summary> {
    worker("inspect", Path::new("."), path)
}
fn recovery() -> Result<PathBuf> {
    let dir = data::location()?.with_file_name("gds-mail-recovery");
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    Ok(dir)
}
fn lock(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?)
}
fn sync(path: &Path) -> Result<()> {
    Ok(File::open(path)?.sync_all()?)
}
fn migration(stage: &Path) -> Result<()> {
    if stage.join("inbox.sqlite3").exists() {
        entities::inbox::Store::open(&stage.join("inbox.sqlite3"))?;
    }
    if stage.join("local-mail.sqlite3").exists() {
        entities::archive::Archive::open(&stage.join("local-mail.sqlite3"))?;
    }
    if stage.join("accounts.sqlite3").exists() {
        entities::accounts::Profiles::open(stage)?.list()?;
    }
    if stage.join("pop3.sqlite3").exists() {
        entities::pop3::Store::open(stage)?.sources()?;
    }
    if stage.join("contacts.sqlite3").exists() {
        entities::contacts::Book::open(stage)?;
    }
    Ok(())
}
pub(crate) fn prepare_verified(path: &Path, expected: Option<&str>) -> Result<Prepared> {
    let recovery = recovery()?;
    let preparing = lock(&recovery.join("prepare.lock"))?;
    preparing
        .try_lock()
        .context("Another restore is being prepared")?;
    let pending = recovery.join("pending");
    ensure!(
        !pending.try_exists()?,
        "Another restore is already waiting for restart"
    );
    // An interrupted extraction was never published. Only this exclusive preparer can remove it.
    for entry in fs::read_dir(&recovery)? {
        let entry = entry?;
        if entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(b".extract-")
            && entry.file_type()?.is_dir()
        {
            fs::remove_dir_all(entry.path())?;
        }
    }
    let tmp = tempfile::Builder::new()
        .prefix(".extract-")
        .tempdir_in(&recovery)?;
    let stage = tmp.path().join("profile");
    DirBuilder::new().mode(0o700).create(&stage)?;
    let contents = worker("unpack", &stage, path)?;
    ensure!(
        expected.is_none_or(|v| v == contents.fingerprint),
        "The chosen backup changed after preview"
    );
    migration(&stage)?;
    sync(&stage)?;
    let id = Uuid::new_v4();
    let destination = recovery.join(id.to_string());
    // Publish the complete staging directory first. An interrupted publish cannot affect live mail.
    fs::rename(tmp.path(), &destination)?;
    sync(&recovery)?;
    let mut marker = tempfile::NamedTempFile::new_in(&recovery)?;
    marker.write_all(id.to_string().as_bytes())?;
    marker.as_file().sync_all()?;
    marker.persist_noclobber(pending)?;
    sync(&recovery)?;
    Ok(Prepared {
        contents,
        previous_profile: destination.join("previous"),
    })
}

fn install(recovery: &Path) -> Result<()> {
    let marker = recovery.join("pending");
    if !marker.try_exists()? {
        return Ok(());
    }
    let id: Uuid = fs::read_to_string(&marker)?.parse()?;
    let generation = recovery.join(id.to_string());
    let stage = generation.join("profile");
    let previous = generation.join("previous");
    let live = data::location()?;
    let parent = live.parent().context("No mail profile parent directory")?;
    if stage.try_exists()? {
        if live.try_exists()? {
            ensure!(
                !previous.try_exists()?,
                "Restore has both a live profile and a prior profile; inspect {}",
                generation.display()
            );
            fs::rename(&live, &previous)?;
            sync(parent)?;
            sync(&generation)?;
        }
        fs::rename(&stage, &live)?;
        sync(parent)?;
        sync(&generation)?;
    }
    ensure!(live.is_dir(), "Prepared profile is missing");
    fs::remove_file(marker)?;
    sync(recovery)
}

/// Every GUI and CLI that can open a store retains this shared handle until it exits.
pub(crate) fn session(activate_pending: bool) -> Result<File> {
    let root = recovery()?;
    let guard = lock(&root.join("session.lock"))?;
    guard.lock_shared()?;
    if activate_pending && root.join("pending").try_exists()? {
        guard.unlock()?;
        guard
            .try_lock()
            .context("Close other GDS Mail windows and commands to finish the prepared restore")?;
        install(&root)?;
        guard.lock_shared()?;
    }
    Ok(guard)
}

pub(crate) fn pending() -> Result<Option<PathBuf>> {
    let root = recovery()?;
    let marker = root.join("pending");
    if !marker.try_exists()? {
        return Ok(None);
    }
    let id: Uuid = fs::read_to_string(marker)?.parse()?;
    Ok(Some(root.join(id.to_string()).join("previous")))
}
pub(crate) fn cancel() -> Result<()> {
    let root = recovery()?;
    let guard = lock(&root.join("prepare.lock"))?;
    guard.lock()?;
    let Some(previous) = pending()? else {
        return Ok(());
    };
    let generation = previous.parent().context("Missing restore generation")?;
    ensure!(
        generation.join("profile").is_dir() && !previous.exists(),
        "Restore is being installed"
    );
    fs::remove_file(root.join("pending"))?;
    sync(&root)?;
    fs::remove_dir_all(generation)?;
    sync(&root)
}
