use super::{Export, Saved, retention};
use crate::shared::transfer::Control;
use anyhow::{Context, Result};
use std::{
    fs::{self, DirBuilder},
    io::{ErrorKind, Seek, Write},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

impl Export {
    pub(crate) fn stream(&self, out: &mut dyn Write, control: &Control) -> Result<()> {
        let total = self.bytes.len() as u64;
        let mut done = 0;
        control.progress(done, Some(total));
        for bytes in self.bytes.chunks(64 * 1024) {
            control.check()?;
            out.write_all(bytes)?;
            done += bytes.len() as u64;
            control.progress(done, Some(total));
        }
        Ok(())
    }
}

/// Stage in the destination directory. Commit is the last cancellable boundary.
pub(crate) fn save_stream(
    path: &Path,
    replace: bool,
    control: &Control,
    fill: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<Saved> {
    if !replace && path.try_exists()? {
        return Ok(Saved::Exists);
    }
    let directory = path.parent().context("Missing destination directory")?;
    let mut file = NamedTempFile::new_in(directory)?;
    fill(file.as_file_mut())?;
    file.as_file().sync_all()?;
    control.commit()?;
    if replace {
        file.persist(path)?;
    } else if let Err(e) = file.persist_noclobber(path) {
        if e.error.kind() == ErrorKind::AlreadyExists {
            return Ok(Saved::Exists);
        }
        return Err(e.into());
    }
    Ok(Saved::Written)
}

/// Import a remote viewer copy without buffering the attachment in RAM.
/// The digest directory also identifies external edits for the existing retention policy.
pub(crate) fn viewer_stream(
    name: &str,
    control: &Control,
    fill: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<PathBuf> {
    let dirs = directories::BaseDirs::new().context("Missing user cache directory")?;
    viewer_copy(dirs.cache_dir(), name, control, fill)
}

pub(super) fn viewer_copy(
    cache: &Path,
    name: &str,
    control: &Control,
    fill: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<PathBuf> {
    let base = cache.join("gds-mail/attachments");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&base)?;
    let mut file = NamedTempFile::new_in(&base)?;
    fill(file.as_file_mut())?;
    file.as_file_mut().rewind()?;
    let hash = retention::digest(file.as_file_mut(), || control.check())?;
    let directory = base.join(&hash);
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)?;
    let path = directory.join(name);
    let mut prior = match fs::File::open(&path) {
        Ok(original) => Some(original),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let matches = if let Some(original) = prior.as_mut() {
        original.metadata()?.len() == file.as_file().metadata()?.len()
            && retention::digest(original, || control.check())? == hash
    } else {
        false
    };
    control.commit()?;
    let now = std::time::SystemTime::now();
    if matches && let Some(original) = prior {
        original.set_modified(now)?;
        retention::sweep(&base, now);
        return Ok(path);
    }
    let path = match file.persist_noclobber(&path) {
        Ok(_) => path,
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => {
            // An external editor changed the previous working copy.
            let fresh = tempfile::tempdir_in(&directory)?;
            let path = fresh.path().join(name);
            e.file.persist_noclobber(&path)?;
            let _ = fresh.keep();
            path
        }
        Err(e) => return Err(e.into()),
    };
    retention::sweep(&base, now);
    Ok(path)
}
