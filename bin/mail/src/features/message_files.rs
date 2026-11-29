//! File portal requests and exact-byte exports of message documents.
mod retention;
use anyhow::{Context, Result};
use ashpd::desktop::{
    ResponseError,
    file_chooser::{FileFilter, SelectedFiles},
};
use directories::BaseDirs;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder},
    io::{ErrorKind, Write},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::NamedTempFile;

#[derive(Clone)]
pub(crate) struct Export {
    pub name: String,
    pub bytes: Arc<[u8]>,
}

pub(crate) async fn choose(title: String, name: Option<String>) -> Result<Option<PathBuf>> {
    let response = match name {
        Some(name) => {
            SelectedFiles::save_file()
                .title(&*title)
                .current_name(&*name)
                .send()
                .await?
        }
        None => {
            SelectedFiles::open_file()
                .title(&*title)
                .filter(
                    FileFilter::new("EML")
                        .glob("*.eml")
                        .glob("*.EML")
                        .mimetype("message/rfc822"),
                )
                .send()
                .await?
        }
    };
    match response.response() {
        Ok(files) => files
            .uris()
            .first()
            .map(|uri| {
                url::Url::parse(uri.as_str())?
                    .to_file_path()
                    .map_err(|()| anyhow::anyhow!("Expected a local file"))
            })
            .transpose(),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(crate) enum Saved {
    Written,
    Exists,
}

impl Export {
    pub(crate) fn write(&self, path: &Path, overwrite: bool) -> Result<Saved> {
        let parent = path.parent().context("Missing file directory")?;
        let mut temp = NamedTempFile::new_in(parent)?;
        temp.write_all(&self.bytes)?;
        temp.as_file().sync_all()?;
        if overwrite {
            temp.persist(path)?;
        } else if let Err(error) = temp.persist_noclobber(path) {
            return if error.error.kind() == ErrorKind::AlreadyExists {
                Ok(Saved::Exists)
            } else {
                Err(error.into())
            };
        }
        Ok(Saved::Written)
    }

    /// A desktop application can keep this local file after the message closes.
    pub(crate) fn external_path(&self) -> Result<PathBuf> {
        let dirs = BaseDirs::new().context("Missing user cache directory")?;
        let path = self.viewer_copy(dirs.cache_dir())?;
        let now = std::time::SystemTime::now();
        fs::File::open(&path)?.set_modified(now)?;
        retention::sweep(&dirs.cache_dir().join("gds-mail/attachments"), now);
        Ok(path)
    }

    fn viewer_copy(&self, cache: &Path) -> Result<PathBuf> {
        let directory = cache
            .join("gds-mail/attachments")
            .join(format!("{:x}", Sha256::digest(&self.bytes)));
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)?;
        let path = directory.join(&self.name);
        if matches!(self.write(&path, false)?, Saved::Written) || fs::read(&path)? == *self.bytes {
            return Ok(path);
        }

        // Preserve changes an external editor made to an earlier working copy.
        let fresh = tempfile::tempdir_in(&directory)?;
        let path = fresh.path().join(&self.name);
        self.write(&path, false)?;
        let _ = fresh.keep();
        Ok(path)
    }
}

#[cfg(test)]
mod tests;
