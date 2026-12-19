mod pool;
#[cfg(test)]
mod tests;

use super::super::*;
use crate::service::task_manager::Scope;
use ::smb::{
    CreateOptions, Directory, FileAccessMask, FileAttributes, FileBasicInformation, FileCreateArgs,
    FileDirectoryInformation, FileDispositionInformation, FileRenameInformation,
    FileStandardInformation, Resource, ResourceHandle, UncPath,
};
use futures_lite::StreamExt;
#[cfg(test)]
use std::sync::Mutex as SyncMutex;
use std::{sync::Arc, time::Duration};
#[cfg(test)]
use tokio_util::sync::CancellationToken;

use pool::{
    ClassifiedError, LiveSmbBackend, RetryPolicy, SharePool, acquire_initial_share,
    classify_smb_error,
};
#[cfg(test)]
use pool::{SmbBackend, SmbFailureKind, map_smb_error};

const SMB_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

struct ShareUnc {
    share: String,
    unc: UncPath,
}

struct OpenedResource {
    resource: Resource,
    generation_id: u64,
}

struct FinishOutcome<T> {
    result: Result<T, Error>,
    should_rotate: bool,
}

pub(super) struct Client {
    pool: SharePool<LiveSmbBackend>,
    server: String,
}

impl Client {
    pub(super) async fn connect(
        scope: &Scope,
        address: &Address,
        credentials: Credentials,
    ) -> Result<Self, Error> {
        let cancel = scope.token();
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let server = if address.host().contains(':') {
            format!("[{}]:{}", address.host(), address.port())
        } else if address.port() == 445 {
            address.host().to_owned()
        } else {
            format!("{}:{}", address.host(), address.port())
        };
        let user = address.username();
        let backend = LiveSmbBackend {
            server: server.clone(),
            user,
            credentials,
        };
        let client = Self {
            pool: SharePool::new(backend),
            server,
        };
        let share = if address.path() == "/" {
            "IPC$".to_owned()
        } else {
            client.parse_unc(address)?.share
        };
        acquire_initial_share(&client.pool, &share, &cancel, SMB_CONNECT_TIMEOUT).await?;
        Ok(client)
    }

    fn parse_unc(&self, address: &Address) -> Result<ShareUnc, Error> {
        let path = address.path();
        let mut parts = path.trim_start_matches('/').splitn(2, '/');
        let share = parts
            .next()
            .filter(|v| !v.is_empty())
            .ok_or(Error::Unsupported("select an SMB share first"))?;
        let unc = UncPath::new(&self.server)
            .and_then(|v| v.with_share(share))
            .map_err(|e| Error::protocol("SMB path", e))?
            .with_path(parts.next().unwrap_or_default());
        Ok(ShareUnc {
            share: share.to_owned(),
            unc,
        })
    }

    async fn create_file_with_retry(
        &self,
        share: &str,
        unc: &UncPath,
        operation: &'static str,
        args: &FileCreateArgs,
        policy: RetryPolicy,
    ) -> Result<OpenedResource, Error> {
        self.pool
            .execute_with_retry(share, policy, |inner, generation_id| async move {
                inner
                    .create_file(unc, args)
                    .await
                    .map(|resource| OpenedResource {
                        resource,
                        generation_id,
                    })
                    .map_err(|error| ClassifiedError::protocol(operation, error))
            })
            .await
    }

    fn handle(resource: &Resource) -> &ResourceHandle {
        match resource {
            Resource::File(file) => file.handle(),
            Resource::Directory(dir) => dir.handle(),
            Resource::Pipe(pipe) => pipe.handle(),
        }
    }

    async fn finish<T>(resource: Resource, result: Result<T, ClassifiedError>) -> FinishOutcome<T> {
        let closed = Self::handle(&resource)
            .close()
            .await
            .map_err(|error| ClassifiedError::protocol("SMB close", error));
        match (result, closed) {
            (Ok(value), Ok(())) => FinishOutcome {
                result: Ok(value),
                should_rotate: false,
            },
            (Err(failure), Ok(())) | (Ok(_), Err(failure)) => FinishOutcome {
                result: Err(failure.error),
                should_rotate: failure.kind.should_rotate(),
            },
            (Err(op_failure), Err(close_failure)) => FinishOutcome {
                result: Err(Error::protocol(
                    "SMB operation and close",
                    anyhow::anyhow!("{}; {}", op_failure.error, close_failure.error),
                )),
                should_rotate: op_failure.kind.should_rotate()
                    || close_failure.kind.should_rotate(),
            },
        }
    }

    async fn finish_on_generation<T>(
        &self,
        generation_id: u64,
        resource: Resource,
        result: Result<T, ClassifiedError>,
    ) -> Result<T, Error> {
        let outcome = Self::finish(resource, result).await;
        if outcome.should_rotate {
            self.pool.rotate_generation(generation_id).await;
        }
        outcome.result
    }

    pub(super) async fn list(&self, address: &Address) -> Result<Vec<Entry>, Error> {
        if address.path() == "/" {
            let server = &self.server;
            let listed = self
                .pool
                .execute_with_retry("IPC$", RetryPolicy::Idempotent, |inner, _| async move {
                    inner.list_shares(server).await.map_err(|error| {
                        let kind = classify_smb_error(&error);
                        ClassifiedError::new(Error::ShareList(error.into()), kind)
                    })
                })
                .await?;
            return listed
                .into_iter()
                .filter_map(|v| v.netname.as_ref().map(|name| name.to_string()))
                .filter(|name| !name.ends_with('$'))
                .map(|name| {
                    Ok(Entry {
                        address: address.child(&name)?,
                        name,
                        kind: EntryKind::Directory,
                        size: None,
                        modified: None,
                    })
                })
                .collect();
        }
        let target = self.parse_unc(address)?;
        let args =
            FileCreateArgs::make_open_existing(FileAccessMask::new().with_generic_read(true));
        let opened = self
            .create_file_with_retry(
                &target.share,
                &target.unc,
                "SMB list open",
                &args,
                RetryPolicy::Idempotent,
            )
            .await?;
        let Resource::Directory(directory) = opened.resource else {
            return self
                .finish_on_generation(
                    opened.generation_id,
                    opened.resource,
                    Err(ClassifiedError::terminal(Error::Unsupported(
                        "location is not a directory",
                    ))),
                )
                .await;
        };
        let directory = Arc::new(directory);
        let result = async {
            let mut query = std::pin::pin!(
                Directory::query::<FileDirectoryInformation>(&directory, "*")
                    .await
                    .map_err(|error| ClassifiedError::protocol("SMB directory query", error))?
            );
            let mut entries = Vec::new();
            while let Some(item) = query.next().await {
                let item =
                    item.map_err(|error| ClassifiedError::protocol("SMB directory entry", error))?;
                let name = String::try_from(item.file_name).map_err(|error| {
                    ClassifiedError::terminal(Error::protocol("SMB filename", error))
                })?;
                if matches!(name.as_str(), "." | "..") {
                    continue;
                }
                let kind = Self::kind(item.file_attributes);
                let child_address = address.child(&name).map_err(ClassifiedError::terminal)?;
                entries.push(Entry {
                    address: child_address,
                    name,
                    kind,
                    size: (kind == EntryKind::File).then_some(item.end_of_file),
                    modified: (!item.last_write_time.is_zero())
                        .then(|| item.last_write_time.into()),
                });
            }
            Ok(entries)
        }
        .await;
        let directory = Arc::try_unwrap(directory)
            .map_err(|_| Error::Unsupported("SMB directory is still in use"))?;
        self.finish_on_generation(opened.generation_id, Resource::Directory(directory), result)
            .await
    }

    fn kind(attributes: FileAttributes) -> EntryKind {
        if attributes.reparse_point() {
            EntryKind::SymbolicLink
        } else if attributes.directory() {
            EntryKind::Directory
        } else {
            EntryKind::File
        }
    }

    fn stat_size(kind: EntryKind, end_of_file: u64) -> Option<u64> {
        (kind == EntryKind::File).then_some(end_of_file)
    }

    pub(super) async fn stat(&self, address: &Address) -> Result<Entry, Error> {
        let target = self.parse_unc(address)?;
        let mut args = FileCreateArgs::make_open_existing(
            FileAccessMask::new().with_file_read_attributes(true),
        );
        args.options = args.options.with_open_reparse_point(true);
        let opened = self
            .create_file_with_retry(
                &target.share,
                &target.unc,
                "SMB metadata open",
                &args,
                RetryPolicy::Idempotent,
            )
            .await?;
        let result = async {
            let basic = Self::handle(&opened.resource)
                .query_info::<FileBasicInformation>()
                .await
                .map_err(|error| ClassifiedError::protocol("SMB metadata", error))?;
            let kind = Self::kind(basic.file_attributes);
            let size = if kind == EntryKind::File {
                let standard = Self::handle(&opened.resource)
                    .query_info::<FileStandardInformation>()
                    .await
                    .map_err(|error| ClassifiedError::protocol("SMB size", error))?;
                Self::stat_size(kind, standard.end_of_file)
            } else {
                None
            };
            Ok(Entry {
                address: address.clone(),
                name: address.name(),
                kind,
                size,
                modified: (!basic.last_write_time.is_zero()).then(|| basic.last_write_time.into()),
            })
        }
        .await;
        self.finish_on_generation(opened.generation_id, opened.resource, result)
            .await
    }

    pub(super) async fn mkdir(&self, address: &Address) -> Result<(), Error> {
        let target = self.parse_unc(address)?;
        let args = FileCreateArgs::make_create_new(
            FileAttributes::new().with_directory(true),
            CreateOptions::new().with_directory_file(true),
        );
        let opened = self
            .create_file_with_retry(
                &target.share,
                &target.unc,
                "SMB mkdir",
                &args,
                RetryPolicy::NonIdempotentCreate,
            )
            .await?;
        self.finish_on_generation(opened.generation_id, opened.resource, Ok(()))
            .await
    }

    pub(super) async fn rename(&self, from: &Address, to: &Address) -> Result<(), Error> {
        self.rename_with_mode(from, to, false).await
    }

    pub(super) async fn rename_replace(&self, from: &Address, to: &Address) -> Result<(), Error> {
        if let Ok(existing) = self.stat(to).await
            && existing.kind == EntryKind::Directory
        {
            return Err(Error::Unsupported(
                "cannot replace an existing remote directory with a file",
            ));
        }
        self.rename_with_mode(from, to, true).await
    }

    async fn rename_with_mode(
        &self,
        from: &Address,
        to: &Address,
        replace_if_exists: bool,
    ) -> Result<(), Error> {
        let from_target = self.parse_unc(from)?;
        let to_target = self.parse_unc(to)?;
        if from_target.share != to_target.share {
            return Err(Error::Unsupported("rename across SMB shares"));
        }
        let mut args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_delete(true));
        args.options = args.options.with_open_reparse_point(true);
        let opened = self
            .create_file_with_retry(
                &from_target.share,
                &from_target.unc,
                "SMB rename open",
                &args,
                RetryPolicy::Idempotent,
            )
            .await?;
        let result = Self::handle(&opened.resource)
            .set_info(FileRenameInformation {
                replace_if_exists: replace_if_exists.into(),
                root_directory: 0,
                file_name: to_target.unc.path().unwrap_or_default().into(),
            })
            .await
            .map_err(|error| ClassifiedError::protocol("SMB rename", error));
        self.finish_on_generation(opened.generation_id, opened.resource, result)
            .await
    }

    fn remove_args(kind: EntryKind) -> FileCreateArgs {
        let mut args = FileCreateArgs::make_open_existing(FileAccessMask::new().with_delete(true));
        let options = args.options.with_open_reparse_point(true);
        args.options = if kind == EntryKind::Directory {
            options.with_directory_file(true)
        } else {
            options.with_non_directory_file(true)
        };
        args
    }

    pub(super) async fn remove(&self, address: &Address, kind: EntryKind) -> Result<(), Error> {
        let target = self.parse_unc(address)?;
        let args = Self::remove_args(kind);
        let opened = self
            .create_file_with_retry(
                &target.share,
                &target.unc,
                "SMB delete open",
                &args,
                RetryPolicy::Idempotent,
            )
            .await?;
        let result = Self::handle(&opened.resource)
            .set_info(FileDispositionInformation::default())
            .await
            .map_err(|error| ClassifiedError::protocol("SMB delete", error));
        self.finish_on_generation(opened.generation_id, opened.resource, result)
            .await
    }

    pub(super) async fn open(
        &self,
        address: &Address,
        create: bool,
    ) -> Result<super::Stream, Error> {
        let target = self.parse_unc(address)?;
        let (args, policy) = if create {
            (
                FileCreateArgs::make_create_new(
                    FileAttributes::new(),
                    CreateOptions::new().with_non_directory_file(true),
                ),
                RetryPolicy::NonIdempotentCreate,
            )
        } else {
            (
                FileCreateArgs::make_open_existing(FileAccessMask::new().with_generic_read(true)),
                RetryPolicy::Idempotent,
            )
        };
        let opened = self
            .create_file_with_retry(&target.share, &target.unc, "SMB file open", &args, policy)
            .await?;
        match opened.resource {
            Resource::File(file) => Ok(super::Stream::smb(file)),
            other => {
                self.finish_on_generation(
                    opened.generation_id,
                    other,
                    Err(ClassifiedError::terminal(Error::Unsupported(
                        "not a regular file",
                    ))),
                )
                .await
            }
        }
    }

    pub(super) async fn close(&self) -> Result<(), Error> {
        self.pool.close().await
    }
}
