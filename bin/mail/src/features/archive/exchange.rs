use super::mbox;
use crate::entities::archive::{Archive, Stored, stream};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, ErrorKind, Read, Seek, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Debug, Default, Serialize)]
pub(crate) struct Report {
    pub completed: usize,
    pub duplicates: Vec<String>,
    pub failures: Vec<(String, String)>,
    pub cancelled: bool,
    pub resumed_after: u64,
}
impl Report {
    fn record(&mut self, result: Result<Stored>, source: String) {
        match result {
            Ok(s) if s.duplicate => self.duplicates.push(source),
            Ok(_) => self.completed += 1,
            Err(e) => self.failures.push((source, format!("{e:#}"))),
        }
    }
}
fn fingerprint(file: &File) -> Result<String> {
    let m = file.metadata()?;
    Ok(format!(
        "{}:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec()
    ))
}
fn one(
    db: &mut Archive,
    folder: &str,
    path: &Path,
    report: &mut Report,
    running: &impl Fn() -> bool,
) -> Result<()> {
    let path = path.canonicalize()?;
    let mut file = File::open(&path)?;
    ensure!(file.metadata()?.is_file(), "Expected a regular file");
    let mut first = Vec::new();
    BufReader::new(&file)
        .take(4096)
        .read_until(b'\n', &mut first)?;
    file.rewind()?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if ext == "eml" || !matches!(ext.as_str(), "mbox" | "mbx") && !mbox::looks_like(&first) {
        let source = path.display().to_string();
        let result = db.put(folder, &mut file, &source, None, running);
        if running() {
            report.record(result, source);
        }
        return Ok(());
    }
    let stamp = fingerprint(&file)?;
    let (offset, mut ordinal) = db.resume(folder, &path, &stamp)?;
    report.resumed_after += ordinal;
    let monitor = file.try_clone()?;
    let mut records = mbox::Records::new(file, offset)?;
    while let Some((mut record, next)) = records.next(running)? {
        let source = format!("{}#{}", path.display(), ordinal + 1);
        let result = db.put(folder, record.as_file_mut(), &source, None, running);
        if !running() {
            return Ok(());
        }
        report.record(result, source);
        ordinal += 1;
        ensure!(
            fingerprint(&monitor)? == stamp,
            "Mailbox changed during import"
        );
        db.checkpoint(folder, &path, &stamp, next, ordinal)?;
    }
    db.finish(folder, &path, &stamp)
}
pub(crate) fn import(
    db: &mut Archive,
    folder: &str,
    paths: &[PathBuf],
    running: &impl Fn() -> bool,
) -> Result<Report> {
    db.require_folder(folder)?;
    let mut report = Report::default();
    let mut queue = paths.iter().cloned().rev().collect::<Vec<_>>();
    while let Some(path) = queue.pop() {
        if !running() {
            break;
        }
        let result = (|| -> Result<()> {
            if path.is_dir() {
                let mut entries = Vec::new();
                for entry in path.read_dir()? {
                    let entry = entry?;
                    let ty = entry.file_type()?;
                    if ty.is_dir()
                        || ty.is_file()
                            && entry
                                .path()
                                .extension()
                                .and_then(|s| s.to_str())
                                .is_some_and(|s| {
                                    ["eml", "mbx", "mbox"]
                                        .iter()
                                        .any(|ext| s.eq_ignore_ascii_case(ext))
                                })
                    {
                        entries.push(entry.path());
                    }
                }
                entries.sort();
                queue.extend(entries.into_iter().rev());
                Ok(())
            } else {
                one(db, folder, &path, &mut report, running)
            }
        })();
        if let Err(e) = result
            && running()
        {
            report
                .failures
                .push((path.display().to_string(), format!("{e:#}")));
        }
    }
    report.cancelled = !running();
    Ok(report)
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
        Err(mut e) if e.error.kind() == ErrorKind::AlreadyExists => {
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
pub(crate) fn export(
    db: &Archive,
    folder: &str,
    path: &Path,
    as_mbox: bool,
    running: &impl Fn() -> bool,
) -> Result<Report> {
    let members = db.members(folder)?;
    let mut report = Report::default();
    if as_mbox {
        if let Err(e) = super::staged::write(db, folder, &members, path, &mut report, running)
            && running()
        {
            report
                .failures
                .push((path.display().to_string(), format!("{e:#}")));
        }
    } else {
        fs::create_dir_all(path).context("Cannot create EML export directory")?;
        for (id, hash, _) in members {
            if !running() {
                break;
            }
            let dest = path.join(format!("{id}.eml"));
            let result = (|| -> Result<bool> {
                if dest.exists() {
                    ensure!(
                        stream(File::open(&dest)?, std::io::sink(), running)?.1 == hash,
                        "Existing EML has different bytes"
                    );
                    return Ok(false);
                }
                let mut tmp = NamedTempFile::new_in(path)?;
                ensure!(
                    stream(db.raw(&id)?, &mut tmp, running)?.1 == hash,
                    "Damaged local message"
                );
                publish(tmp, &dest, running)
            })();
            match result {
                Ok(true) => report.completed += 1,
                Ok(false) => report.duplicates.push(dest.display().to_string()),
                Err(e) if running() => report
                    .failures
                    .push((dest.display().to_string(), format!("{e:#}"))),
                _ => {}
            }
        }
    }
    report.cancelled = !running();
    Ok(report)
}
