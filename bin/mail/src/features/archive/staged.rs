//! Durable mbox export checkpoints. The final path appears only after all records
//! are committed. A partial final copy can always be rebuilt from the spool.
use super::{Report, mbox};
use crate::entities::archive::{Archive, stream};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufWriter, Seek, SeekFrom, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
};
use tempfile::NamedTempFile;

#[derive(Default, Serialize, Deserialize)]
struct Position {
    manifest: String,
    records: usize,
    bytes: u64,
}
pub(super) fn write(
    db: &Archive,
    folder: &str,
    members: &[(String, String, String)],
    output: &Path,
    report: &mut Report,
    running: &impl Fn() -> bool,
) -> Result<()> {
    let target = parent(output)
        .canonicalize()?
        .join(output.file_name().context("Missing mbox filename")?);
    let mut namespace = Sha256::new();
    namespace.update(folder.as_bytes());
    namespace.update(target.as_os_str().as_bytes());
    let root = db
        .transfer_directory()?
        .join(format!("{:x}", namespace.finalize()));
    fs::create_dir_all(&root)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("lock"))?;
    lock.try_lock()
        .context("An export to this mailbox is already running")?;
    let manifest = format!("{:x}", Sha256::digest(serde_json::to_vec(members)?));
    let checkpoint = root.join("position.json");
    let spool = root.join("messages");
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .truncate(false)
        .create(true)
        .open(&spool)?;
    let position = match File::open(&checkpoint) {
        Ok(file) => {
            serde_json::from_reader::<_, Position>(file).context("Invalid export checkpoint")?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Position::default(),
        Err(e) => return Err(e.into()),
    };
    let mut position = if position.manifest == manifest
        && position.records <= members.len()
        && position.bytes <= file.metadata()?.len()
    {
        position
    } else {
        Position {
            manifest,
            ..Default::default()
        }
    };
    report.resumed_after = position.records as u64;
    file.set_len(position.bytes)?;
    file.seek(SeekFrom::Start(position.bytes))?;
    for (id, hash, date) in &members[position.records..] {
        let raw = db.raw(id)?;
        let len = raw.len();
        let mut out = BufWriter::new(&mut file);
        mbox::write_record(raw, len, hash, date, &mut out, running)?;
        out.flush()?;
        drop(out);
        file.sync_data()?;
        position.records += 1;
        position.bytes = file.stream_position()?;
        let mut durable = NamedTempFile::new_in(&root)?;
        serde_json::to_writer(&mut durable, &position)?;
        durable.as_file().sync_all()?;
        durable.persist(&checkpoint)?;
        File::open(&root)?.sync_all()?;
    }
    ensure!(running(), "Transfer cancelled");
    file.rewind()?;
    let mut temp = NamedTempFile::new_in(parent(output))?;
    stream(&file, &mut temp, running)?;
    if publish(temp, output, running)? {
        report.completed = members.len();
    } else {
        report.duplicates.push(output.display().to_string());
    }
    fs::remove_file(spool)?;
    if checkpoint.exists() {
        fs::remove_file(checkpoint)?;
    }
    Ok(())
}

pub(super) fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
pub(super) fn publish(
    mut tmp: NamedTempFile,
    path: &Path,
    running: &impl Fn() -> bool,
) -> Result<bool> {
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    ensure!(running(), "Transfer cancelled");
    match tmp.persist_noclobber(path) {
        Ok(_) => {
            File::open(parent(path))?.sync_all()?;
            Ok(true)
        }
        Err(mut e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            e.file.rewind()?;
            ensure!(
                stream(e.file.as_file(), std::io::sink(), running)?
                    == stream(File::open(path)?, std::io::sink(), running)?,
                "A different file already exists at the destination"
            );
            Ok(false)
        }
        Err(e) => Err(e.into()),
    }
}
