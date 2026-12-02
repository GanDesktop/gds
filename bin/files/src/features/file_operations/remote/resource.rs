use super::Error;
use gds::service::remote::{Address, EntryKind, Session};
use std::{future::Future, path::PathBuf, pin::Pin};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub(crate) enum Resource {
    Local(PathBuf),
    Remote { address: Address, session: Session },
}

impl Resource {
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Local(path) => path.display().to_string(),
            Self::Remote { address, .. } => address.to_string(),
        }
    }

    /// # Errors
    /// Rejects local paths without a valid UTF-8 leaf name.
    pub(crate) fn name(&self) -> Result<String, Error> {
        match self {
            Self::Local(path) => path
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_owned)
                .ok_or(Error::Unsupported(
                    "remote transfers require UTF-8 leaf names",
                )),
            Self::Remote { address, .. } => Ok(address.name()),
        }
    }

    /// # Errors
    /// Rejects invalid leaf names for remote protocols.
    pub(crate) fn child(&self, name: &str) -> Result<Self, Error> {
        Address::validate_name(name, gds::service::remote::Protocol::Sftp)?;
        Ok(match self {
            Self::Local(path) => Self::Local(path.join(name)),
            Self::Remote { address, session } => Self::Remote {
                address: address.child(name)?,
                session: session.clone(),
            },
        })
    }

    /// # Errors
    /// Reports metadata inspection failures on local or remote storage.
    pub(super) async fn kind(&self) -> Result<EntryKind, Error> {
        match self {
            Self::Local(path) => {
                let m = tokio::fs::symlink_metadata(path).await?;
                Ok(if m.is_symlink() {
                    EntryKind::SymbolicLink
                } else if m.is_dir() {
                    EntryKind::Directory
                } else if m.is_file() {
                    EntryKind::File
                } else {
                    EntryKind::Other
                })
            }
            Self::Remote { address, session } => Ok(session.stat(address).await?.kind),
        }
    }

    /// # Errors
    /// Reports directory listing failures on local or remote storage.
    pub(super) async fn children(&self) -> Result<Vec<Self>, Error> {
        match self {
            Self::Local(path) => {
                let mut dir = tokio::fs::read_dir(path).await?;
                let mut children = Vec::new();
                while let Some(entry) = dir.next_entry().await? {
                    children.push(Self::Local(entry.path()));
                }
                Ok(children)
            }
            Self::Remote { address, session } => Ok(session
                .list(address)
                .await?
                .entries
                .into_iter()
                .map(|entry| Self::Remote {
                    address: entry.address,
                    session: session.clone(),
                })
                .collect()),
        }
    }

    /// # Errors
    /// Reports directory creation failures on local or remote storage.
    pub(super) async fn mkdir(&self) -> Result<(), Error> {
        match self {
            Self::Local(path) => Ok(tokio::fs::create_dir(path).await?),
            Self::Remote { address, session } => Ok(session.mkdir(address).await?),
        }
    }

    /// # Errors
    /// Reports removal failures on local or remote storage.
    pub(super) async fn remove(&self, kind: EntryKind) -> Result<(), Error> {
        match self {
            Self::Local(path) if kind == EntryKind::Directory => {
                Ok(tokio::fs::remove_dir(path).await?)
            }
            Self::Local(path) => Ok(tokio::fs::remove_file(path).await?),
            Self::Remote { address, session } => Ok(session.remove(address, kind).await?),
        }
    }

    /// Recursively remove a resource tree without following symbolic links.
    ///
    /// # Errors
    /// Reports cancellation or local/remote removal failures.
    pub(super) fn remove_tree<'a>(
        &'a self,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>> {
        Box::pin(async move {
            let kind = cancel
                .run_until_cancelled(self.kind())
                .await
                .ok_or(Error::Cancelled)??;
            if kind == EntryKind::Directory {
                let children = cancel
                    .run_until_cancelled(self.children())
                    .await
                    .ok_or(Error::Cancelled)??;
                for child in children {
                    child.remove_tree(cancel).await?;
                }
            }
            cancel
                .run_until_cancelled(self.remove(kind))
                .await
                .ok_or(Error::Cancelled)?
        })
    }

    /// Open an existing local or remote file for sequential reading.
    ///
    /// Local files are opened off the async worker pool with `O_NOFOLLOW | O_NONBLOCK`
    /// and verified via `fstat` to be regular files, preventing symlink/FIFO TOCTOU races.
    ///
    /// # Errors
    /// Reports stream open, regular-file verification, or task scheduling failures.
    pub(super) async fn open_read(
        &self,
        tasks: &gds::service::task_manager::Scope,
    ) -> Result<ReadStream, Error> {
        Ok(match self {
            Self::Local(path) => {
                let path = path.clone();
                let opened = tasks
                    .spawn_blocking_named("Open local upload source", move || {
                        gds::persistence::regular_file::open(
                            &path,
                            gds::persistence::regular_file::SymlinkPolicy::Reject,
                        )
                    })
                    .await??;
                ReadStream::Local(tokio::fs::File::from_std(opened.file))
            }
            Self::Remote { address, session } => ReadStream::Remote(session.open(address).await?),
        })
    }

    /// Create a brand-new local or remote file exclusively for sequential writing.
    ///
    /// # Errors
    /// Reports exclusive creation failures on local or remote storage.
    pub(super) async fn create_new(&self) -> Result<WriteStream, Error> {
        Ok(match self {
            Self::Local(path) => WriteStream::Local(
                tokio::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .await?,
            ),
            Self::Remote { address, session } => {
                WriteStream::Remote(session.create_new(address).await?)
            }
        })
    }
}

pub(super) enum ReadStream {
    Local(tokio::fs::File),
    Remote(gds::service::remote::Stream),
}

impl ReadStream {
    /// # Errors
    /// Propagates stream read errors.
    pub(super) async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        match self {
            Self::Local(file) => Ok(file.read(buffer).await?),
            Self::Remote(file) => Ok(file.read(buffer).await?),
        }
    }

    /// # Errors
    /// Propagates remote close errors.
    pub(super) async fn close(self) -> Result<(), Error> {
        match self {
            Self::Local(file) => {
                drop(file);
                Ok(())
            }
            Self::Remote(file) => Ok(file.close().await?),
        }
    }
}

pub(super) enum WriteStream {
    Local(tokio::fs::File),
    Remote(gds::service::remote::Stream),
}

impl WriteStream {
    /// # Errors
    /// Propagates stream write errors.
    pub(super) async fn write_all(&mut self, buffer: &[u8]) -> Result<(), Error> {
        match self {
            Self::Local(file) => Ok(file.write_all(buffer).await?),
            Self::Remote(file) => Ok(file.write_all(buffer).await?),
        }
    }

    /// # Errors
    /// Propagates flush, sync or remote close errors.
    pub(super) async fn close(self) -> Result<(), Error> {
        match self {
            Self::Local(mut file) => {
                file.flush().await?;
                file.sync_all().await?;
                Ok(())
            }
            Self::Remote(file) => Ok(file.close().await?),
        }
    }
}
