use super::Error;
#[cfg(test)]
use super::mock::{MockReader, MockServer, MockWriter};
use crate::features::file_operations::snapshot::Snapshot;
use gds::service::remote::{Address, EntryKind, Session};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    time::SystemTime,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub(crate) enum Resource {
    Local(PathBuf),
    Remote {
        address: Address,
        session: Session,
    },
    #[cfg(test)]
    MockRemote {
        address: Address,
        server: MockServer,
    },
}

/// Lightweight metadata snapshot inspected from either a local path or a remote entry.
#[derive(Clone, Debug)]
pub(crate) struct ResourceMeta {
    pub(crate) kind: EntryKind,
    pub(crate) size: Option<u64>,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) local_snapshot: Option<Snapshot>,
}

/// One child entry yielded by listing a local or remote directory.
#[derive(Clone)]
pub(crate) struct ResourceEntry {
    pub(crate) resource: Resource,
    pub(crate) name: String,
    pub(crate) meta: ResourceMeta,
}

impl Resource {
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Local(path) => path.display().to_string(),
            Self::Remote { address, .. } => address.to_string(),
            #[cfg(test)]
            Self::MockRemote { address, .. } => address.to_string(),
        }
    }

    pub(crate) fn remote_address(&self) -> Option<&Address> {
        match self {
            Self::Local(_) => None,
            Self::Remote { address, .. } => Some(address),
            #[cfg(test)]
            Self::MockRemote { address, .. } => Some(address),
        }
    }

    pub(crate) fn local_path(&self) -> Option<&Path> {
        match self {
            Self::Local(path) => Some(path.as_path()),
            Self::Remote { .. } => None,
            #[cfg(test)]
            Self::MockRemote { .. } => None,
        }
    }

    /// Path representation used purely for conflict-dialog context and parent labels.
    pub(crate) fn display_path(&self) -> PathBuf {
        match self {
            Self::Local(path) => path.clone(),
            Self::Remote { address, .. } => {
                PathBuf::from(format!("/{}{}", address.host(), address.path()))
            }
            #[cfg(test)]
            Self::MockRemote { address, .. } => {
                PathBuf::from(format!("/{}{}", address.host(), address.path()))
            }
        }
    }

    pub(crate) fn parent_resource(&self) -> Option<Self> {
        match self {
            Self::Local(path) => path
                .parent()
                .map(|parent| Self::Local(parent.to_path_buf())),
            Self::Remote { address, session } => address.parent().map(|parent| Self::Remote {
                address: parent,
                session: session.clone(),
            }),
            #[cfg(test)]
            Self::MockRemote { address, server } => {
                address.parent().map(|parent| Self::MockRemote {
                    address: parent,
                    server: server.clone(),
                })
            }
        }
    }

    /// Returns whether two remote resources live in the same server-side atomic rename scope.
    pub(crate) fn same_rename_scope(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Remote { address: a, .. }, Self::Remote { address: b, .. }) => {
                a.same_rename_scope(b)
            }
            #[cfg(test)]
            (Self::MockRemote { address: a, .. }, Self::MockRemote { address: b, .. }) => {
                a.same_rename_scope(b)
            }
            _ => false,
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
            #[cfg(test)]
            Self::MockRemote { address, .. } => Ok(address.name()),
        }
    }

    /// # Errors
    /// Rejects invalid leaf names for remote protocols.
    pub(crate) fn child(&self, name: &str) -> Result<Self, Error> {
        let protocol = self
            .remote_address()
            .map_or(gds::service::remote::Protocol::Sftp, Address::protocol);
        Address::validate_name(name, protocol)?;
        Ok(match self {
            Self::Local(path) => Self::Local(path.join(name)),
            Self::Remote { address, session } => Self::Remote {
                address: address.child(name)?,
                session: session.clone(),
            },
            #[cfg(test)]
            Self::MockRemote { address, server } => Self::MockRemote {
                address: address.child(name)?,
                server: server.clone(),
            },
        })
    }

    /// # Errors
    /// Reports metadata inspection failures on local or remote storage.
    pub(super) async fn kind(&self) -> Result<EntryKind, Error> {
        Ok(self.inspect_entry().await?.kind)
    }

    /// Inspect kind, size, modification time, and (for local entries) replacement snapshot without
    /// following symlinks.
    ///
    /// # Errors
    /// Reports missing entries or metadata read failures.
    pub(crate) async fn inspect_entry(&self) -> Result<ResourceMeta, Error> {
        match self {
            Self::Local(path) => {
                let m = tokio::fs::symlink_metadata(path).await?;
                let kind = local_metadata_kind(&m);
                let size = (kind == EntryKind::File).then_some(m.len());
                let modified = m.modified().ok();
                Ok(ResourceMeta {
                    kind,
                    size,
                    modified,
                    local_snapshot: Some(Snapshot::from_metadata(&m)),
                })
            }
            Self::Remote { address, session } => {
                let entry = session.stat(address).await?;
                Ok(ResourceMeta {
                    kind: entry.kind,
                    size: entry.size,
                    modified: entry.modified,
                    local_snapshot: None,
                })
            }
            #[cfg(test)]
            Self::MockRemote { address, server } => {
                let (kind, size, modified) = server.stat(&address.path())?;
                Ok(ResourceMeta {
                    kind,
                    size,
                    modified,
                    local_snapshot: None,
                })
            }
        }
    }

    /// List direct children together with metadata for conflict checks and folder merge expansion.
    ///
    /// # Errors
    /// Reports directory enumeration failures.
    pub(crate) async fn list_entries(&self) -> Result<Vec<ResourceEntry>, Error> {
        match self {
            Self::Local(path) => {
                let mut dir = tokio::fs::read_dir(path).await?;
                let mut entries = Vec::new();
                while let Some(entry) = dir.next_entry().await? {
                    let child_path = entry.path();
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let meta = match tokio::fs::symlink_metadata(&child_path).await {
                        Ok(m) => {
                            let kind = local_metadata_kind(&m);
                            ResourceMeta {
                                kind,
                                size: (kind == EntryKind::File).then_some(m.len()),
                                modified: m.modified().ok(),
                                local_snapshot: Some(Snapshot::from_metadata(&m)),
                            }
                        }
                        Err(_) => ResourceMeta {
                            kind: EntryKind::Other,
                            size: None,
                            modified: None,
                            local_snapshot: None,
                        },
                    };
                    entries.push(ResourceEntry {
                        resource: Self::Local(child_path),
                        name,
                        meta,
                    });
                }
                Ok(entries)
            }
            Self::Remote { address, session } => Ok(session
                .list(address)
                .await?
                .entries
                .into_iter()
                .map(|entry| ResourceEntry {
                    resource: Self::Remote {
                        address: entry.address,
                        session: session.clone(),
                    },
                    name: entry.name,
                    meta: ResourceMeta {
                        kind: entry.kind,
                        size: entry.size,
                        modified: entry.modified,
                        local_snapshot: None,
                    },
                })
                .collect()),
            #[cfg(test)]
            Self::MockRemote { address, server } => Ok(server
                .list(address)?
                .into_iter()
                .map(|(child_addr, name, kind, size, modified)| ResourceEntry {
                    resource: Self::MockRemote {
                        address: child_addr,
                        server: server.clone(),
                    },
                    name,
                    meta: ResourceMeta {
                        kind,
                        size,
                        modified,
                        local_snapshot: None,
                    },
                })
                .collect()),
        }
    }

    /// # Errors
    /// Reports directory listing failures on local or remote storage.
    pub(super) async fn children(&self) -> Result<Vec<Self>, Error> {
        Ok(self
            .list_entries()
            .await?
            .into_iter()
            .map(|entry| entry.resource)
            .collect())
    }

    /// # Errors
    /// Reports directory creation failures on local or remote storage.
    pub(super) async fn mkdir(&self) -> Result<(), Error> {
        match self {
            Self::Local(path) => Ok(tokio::fs::create_dir(path).await?),
            Self::Remote { address, session } => Ok(session.mkdir(address).await?),
            #[cfg(test)]
            Self::MockRemote { address, server } => server.mkdir(&address.path()),
        }
    }

    /// Perform an atomic server-side rename within the same remote connection/share.
    ///
    /// # Errors
    /// Reports protocol errors, cross-share attempts, or non-remote targets.
    pub(super) async fn rename_to(&self, target: &Self, replace: bool) -> Result<(), Error> {
        match (self, target) {
            (
                Self::Remote {
                    address: from,
                    session,
                },
                Self::Remote { address: to, .. },
            ) => {
                if replace {
                    session.rename_replace(from, to).await?;
                } else {
                    session.rename(from, to).await?;
                }
                Ok(())
            }
            #[cfg(test)]
            (
                Self::MockRemote {
                    address: from,
                    server,
                },
                Self::MockRemote { address: to, .. },
            ) => server.rename(from, to, replace),
            _ => Err(Error::Unsupported(
                "server-side rename requires matching remote endpoints",
            )),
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
            #[cfg(test)]
            Self::MockRemote { address, server } => server.remove(&address.path(), kind),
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
            #[cfg(test)]
            Self::MockRemote { address, server } => {
                ReadStream::Mock(server.open_reader(&address.path())?)
            }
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
            #[cfg(test)]
            Self::MockRemote { address, server } => {
                WriteStream::Mock(server.create_new_writer(&address.path())?)
            }
        })
    }
}

fn local_metadata_kind(m: &std::fs::Metadata) -> EntryKind {
    if m.is_symlink() {
        EntryKind::SymbolicLink
    } else if m.is_dir() {
        EntryKind::Directory
    } else if m.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    }
}

pub(super) enum ReadStream {
    Local(tokio::fs::File),
    Remote(gds::service::remote::Stream),
    #[cfg(test)]
    Mock(MockReader),
}

impl ReadStream {
    /// # Errors
    /// Propagates stream read errors.
    pub(super) async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Error> {
        match self {
            Self::Local(file) => Ok(file.read(buffer).await?),
            Self::Remote(file) => Ok(file.read(buffer).await?),
            #[cfg(test)]
            Self::Mock(reader) => Ok(reader.read(buffer)),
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
            #[cfg(test)]
            Self::Mock(_) => Ok(()),
        }
    }
}

pub(super) enum WriteStream {
    Local(tokio::fs::File),
    Remote(gds::service::remote::Stream),
    #[cfg(test)]
    Mock(MockWriter),
}

impl WriteStream {
    /// # Errors
    /// Propagates stream write errors.
    pub(super) async fn write_all(&mut self, buffer: &[u8]) -> Result<(), Error> {
        match self {
            Self::Local(file) => Ok(file.write_all(buffer).await?),
            Self::Remote(file) => Ok(file.write_all(buffer).await?),
            #[cfg(test)]
            Self::Mock(writer) => {
                writer.write_all(buffer);
                Ok(())
            }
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
            #[cfg(test)]
            Self::Mock(writer) => {
                writer.close();
                Ok(())
            }
        }
    }
}
