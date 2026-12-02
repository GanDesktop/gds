//! XDG Document Portal file-transfer helper (`org.freedesktop.portal.FileTransfer`).
//!
//! Enables clipboard and drag-and-drop file exchange across sandbox boundaries (Flatpak, Snap,
//! etc.) using the `application/vnd.portal.filetransfer` MIME type. Regular files and directories
//! are exported together via `O_PATH | O_CLOEXEC` descriptors batched to respect D-Bus FD limits,
//! rolling back atomically via `StopTransfer` on any failure so partial selections are never
//! silently exposed.

use std::{path::PathBuf, time::Duration};

/// Standard MIME type carrying an opaque `org.freedesktop.portal.FileTransfer` session key.
pub const MIME_TYPE: &str = "application/vnd.portal.filetransfer";

/// Maximum number of file descriptors sent in a single `AddFiles` D-Bus call.
pub const ADD_FILES_BATCH_SIZE: usize = 16;

/// Bounded wait used when lazily exporting files from a background clipboard/drag writer thread.
pub const DEFAULT_EXPORT_TIMEOUT: Duration = Duration::from_secs(4);

/// Maximum byte length accepted for a decoded transfer key payload.
const MAX_KEY_BYTES: usize = 4096;

/// File write access granted to recipients of a portal file transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferAccess {
    ReadOnly,
    Writable,
}

impl TransferAccess {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    const fn is_writable(self) -> bool {
        matches!(self, Self::Writable)
    }
}

/// Options configuring an exported `org.freedesktop.portal.FileTransfer` session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportOptions {
    pub access: TransferAccess,
    /// Stop the transfer automatically once the receiving peer finishes retrieving files.
    pub auto_stop: bool,
}

impl ExportOptions {
    /// Create export options with `access` and automatic session cleanup enabled.
    #[must_use]
    pub const fn new(access: TransferAccess) -> Self {
        Self {
            access,
            auto_stop: true,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no file paths were provided for portal file transfer")]
    EmptyPaths,
    #[error("portal file transfer path must be absolute: {0}")]
    InvalidPath(PathBuf),
    #[error("portal file transfer key is empty or malformed")]
    InvalidKey,
    #[error("cannot open path {path} for portal file transfer: {source}")]
    Open {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[error("cannot connect to session D-Bus for portal file transfer: {0}")]
    Connection(#[source] zbus::Error),
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[error("portal file transfer request failed: {0}")]
    Portal(#[source] ashpd::Error),
    #[error("portal file transfer timed out")]
    Timeout,
    #[error("portal file transfer was cancelled")]
    Cancelled,
    #[error("portal file transfer is not supported on this platform")]
    UnsupportedPlatform,
}

/// Decodes a raw `application/vnd.portal.filetransfer` MIME payload into a validated session key.
///
/// Tolerates optional trailing NUL bytes or ASCII whitespace emitted by some toolkits while
/// rejecting empty, oversized, non-UTF-8, or control-character-bearing payloads.
#[must_use]
pub fn decode_transfer_key(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() > MAX_KEY_BYTES {
        return None;
    }
    let without_nuls = bytes.trim_ascii_end();
    let trimmed_bytes = strip_trailing_nuls(without_nuls);
    let text = std::str::from_utf8(trimmed_bytes).ok()?;
    let key = text.trim();
    if key.is_empty() || key.chars().any(char::is_control) {
        return None;
    }
    Some(key.to_owned())
}

fn strip_trailing_nuls(mut bytes: &[u8]) -> &[u8] {
    while let Some(rest) = bytes.strip_suffix(b"\0") {
        bytes = rest;
    }
    bytes
}

/// Returns `true` when the current process runs inside a Flatpak or Snap filesystem sandbox.
#[must_use]
pub fn is_sandboxed() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::path::Path::new("/.flatpak-info").exists() || std::env::var_os("SNAP").is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod unix_portal {
    use std::{
        collections::HashSet,
        future::Future,
        os::fd::OwnedFd,
        path::PathBuf,
        sync::atomic::{AtomicBool, Ordering},
        time::Duration,
    };

    use ashpd::documents::file_transfer::{
        AddFilesOptions, FileTransfer, RetrieveFilesOptions, StartTransferOptions,
    };
    use rustix::fs::{Mode, OFlags};
    use tokio::time::Instant;
    use tokio_util::sync::CancellationToken;

    use super::{ADD_FILES_BATCH_SIZE, Error, ExportOptions, TransferAccess};
    use crate::service::task_manager::{self, Scope};

    const ROLLBACK_TIMEOUT: Duration = Duration::from_secs(1);

    async fn await_bounded<F: Future>(
        cancel: &CancellationToken,
        deadline: Option<Instant>,
        fut: F,
    ) -> Result<F::Output, Error> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        enum WaitEvent<T> {
            Cancelled,
            TimedOut,
            Ready(T),
        }
        let event = match deadline {
            Some(deadline) => tokio::select! {
                biased;
                () = cancel.cancelled() => WaitEvent::Cancelled,
                () = tokio::time::sleep_until(deadline) => WaitEvent::TimedOut,
                output = fut => WaitEvent::Ready(output),
            },
            None => tokio::select! {
                biased;
                () = cancel.cancelled() => WaitEvent::Cancelled,
                output = fut => WaitEvent::Ready(output),
            },
        };
        match event {
            WaitEvent::Cancelled => Err(Error::Cancelled),
            WaitEvent::TimedOut => Err(Error::Timeout),
            WaitEvent::Ready(output) => Ok(output),
        }
    }

    async fn rollback_transfer(proxy: &FileTransfer, key: &str, reason: &str) {
        match tokio::time::timeout(ROLLBACK_TIMEOUT, proxy.stop_transfer(key)).await {
            Ok(Ok(())) => {}
            Ok(Err(stop_err)) => {
                tracing::debug!(
                    %stop_err,
                    key = %key,
                    reason,
                    "failed to roll back portal file transfer"
                );
            }
            Err(_) => {
                tracing::debug!(
                    key = %key,
                    reason,
                    "timed out rolling back portal file transfer"
                );
            }
        }
    }

    pub(super) fn open_path_fds(paths: &[PathBuf]) -> Result<Vec<OwnedFd>, Error> {
        if paths.is_empty() {
            return Err(Error::EmptyPaths);
        }
        #[cfg(target_os = "linux")]
        let flags = OFlags::PATH | OFlags::CLOEXEC;
        #[cfg(not(target_os = "linux"))]
        let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;

        let mut seen = HashSet::with_capacity(paths.len());
        let mut fds = Vec::with_capacity(paths.len());
        for path in paths {
            if !path.is_absolute() {
                return Err(Error::InvalidPath(path.clone()));
            }
            if !seen.insert(path.as_path()) {
                continue;
            }
            let fd = rustix::fs::open(path, flags, Mode::empty()).map_err(|errno| Error::Open {
                path: path.clone(),
                source: std::io::Error::from(errno),
            })?;
            fds.push(fd);
        }
        if fds.is_empty() {
            return Err(Error::EmptyPaths);
        }
        Ok(fds)
    }

    pub(super) async fn open_path_fds_in(
        scope: &Scope,
        paths: &[PathBuf],
        cancel: &CancellationToken,
        deadline: Option<Instant>,
    ) -> Result<Vec<OwnedFd>, Error> {
        if paths.is_empty() {
            return Err(Error::EmptyPaths);
        }
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let owned = paths.to_vec();
        let open_task = scope.spawn_blocking_named("Open portal file transfer paths", move || {
            open_path_fds(&owned)
        });
        match await_bounded(cancel, deadline, open_task).await? {
            Ok(result) => result,
            Err(task_manager::Error::Closed(_)) => Err(Error::Cancelled),
            Err(error) => Err(Error::Open {
                path: paths.first().cloned().unwrap_or_default(),
                source: std::io::Error::other(error),
            }),
        }
    }

    pub(super) async fn export_files_with_proxy(
        proxy: &FileTransfer,
        fds: Vec<OwnedFd>,
        options: ExportOptions,
        cancel: &CancellationToken,
        deadline: Option<Instant>,
    ) -> Result<String, Error> {
        if fds.is_empty() {
            return Err(Error::EmptyPaths);
        }
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if deadline.is_some_and(|limit| Instant::now() >= limit) {
            return Err(Error::Timeout);
        }
        let start_started = AtomicBool::new(false);
        let start_fut = async {
            start_started.store(true, Ordering::Relaxed);
            proxy
                .start_transfer(
                    StartTransferOptions::default()
                        .set_writeable(options.access.is_writable())
                        .set_auto_stop(options.auto_stop),
                )
                .await
        };
        tokio::pin!(start_fut);
        let key = match await_bounded(cancel, deadline, start_fut.as_mut()).await {
            Ok(Ok(key)) => key,
            Ok(Err(error)) => return Err(Error::Portal(error)),
            Err(abort_error) => {
                if start_started.load(Ordering::Relaxed)
                    && let Ok(Ok(key)) = tokio::time::timeout(ROLLBACK_TIMEOUT, start_fut).await
                {
                    rollback_transfer(proxy, &key, "aborted during StartTransfer").await;
                }
                return Err(abort_error);
            }
        };
        for batch in fds.chunks(ADD_FILES_BATCH_SIZE) {
            match await_bounded(
                cancel,
                deadline,
                proxy.add_files(&key, batch, AddFilesOptions::default()),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    rollback_transfer(proxy, &key, "AddFiles error").await;
                    return Err(Error::Portal(error));
                }
                Err(abort_error) => {
                    rollback_transfer(proxy, &key, "aborted during AddFiles").await;
                    return Err(abort_error);
                }
            }
        }
        if cancel.is_cancelled() {
            rollback_transfer(proxy, &key, "cancelled after AddFiles").await;
            return Err(Error::Cancelled);
        }
        Ok(key)
    }

    pub(super) async fn retrieve_files_with_proxy(
        proxy: &FileTransfer,
        key: &str,
    ) -> Result<Vec<PathBuf>, Error> {
        let trimmed = key.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            return Err(Error::InvalidKey);
        }
        let raw_paths = proxy
            .retrieve_files(trimmed, RetrieveFilesOptions::default())
            .await
            .map_err(Error::Portal)?;
        let mut resolved = Vec::with_capacity(raw_paths.len());
        let mut seen = HashSet::with_capacity(raw_paths.len());
        for raw in raw_paths {
            if raw.is_empty() {
                continue;
            }
            let path = PathBuf::from(raw);
            if !path.is_absolute() {
                continue;
            }
            if seen.insert(path.clone()) {
                resolved.push(path);
            }
        }
        if resolved.is_empty() {
            return Err(Error::EmptyPaths);
        }
        Ok(resolved)
    }

    async fn export_files_in_bounded(
        scope: &Scope,
        paths: &[PathBuf],
        options: ExportOptions,
        deadline: Option<Instant>,
    ) -> Result<String, Error> {
        let cancel = scope.token();
        let fds = open_path_fds_in(scope, paths, &cancel, deadline).await?;
        let connection = await_bounded(&cancel, deadline, zbus::Connection::session())
            .await?
            .map_err(Error::Connection)?;
        let proxy = await_bounded(&cancel, deadline, FileTransfer::with_connection(connection))
            .await?
            .map_err(Error::Portal)?;
        export_files_with_proxy(&proxy, fds, options, &cancel, deadline).await
    }

    /// Exports local files and directories through `org.freedesktop.portal.FileTransfer`,
    /// opening path descriptors on `scope`'s blocking pool and observing `scope` cancellation.
    ///
    /// # Errors
    /// Reports invalid/unopenable paths, cancellation, D-Bus connection failures, or portal
    /// rejections.
    pub async fn export_files_in(
        scope: &Scope,
        paths: &[PathBuf],
        options: ExportOptions,
    ) -> Result<String, Error> {
        export_files_in_bounded(scope, paths, options, None).await
    }

    /// Exports local files and directories through `org.freedesktop.portal.FileTransfer`.
    ///
    /// # Errors
    /// Reports invalid/unopenable paths, D-Bus connection failures, or portal rejections.
    pub async fn export_files(paths: &[PathBuf], options: ExportOptions) -> Result<String, Error> {
        let fds = open_path_fds(paths)?;
        let connection = zbus::Connection::session()
            .await
            .map_err(Error::Connection)?;
        let proxy = FileTransfer::with_connection(connection)
            .await
            .map_err(Error::Portal)?;
        export_files_with_proxy(&proxy, fds, options, &CancellationToken::new(), None).await
    }

    /// Retrieves exported file paths for a `org.freedesktop.portal.FileTransfer` session `key`.
    ///
    /// # Errors
    /// Reports malformed keys, D-Bus connection failures, portal rejections, or empty results.
    pub async fn retrieve_files(key: &str) -> Result<Vec<PathBuf>, Error> {
        let connection = zbus::Connection::session()
            .await
            .map_err(Error::Connection)?;
        let proxy = FileTransfer::with_connection(connection)
            .await
            .map_err(Error::Portal)?;
        retrieve_files_with_proxy(&proxy, key).await
    }

    /// Blocking bridge for lazily exporting files from a background clipboard or drag-source
    /// writer thread via `scope`. Returns `None` on cancellation, failure, or timeout so the
    /// peer pipe closes cleanly.
    #[must_use]
    pub fn export_files_blocking(
        scope: &Scope,
        paths: &[PathBuf],
        access: TransferAccess,
        timeout: Duration,
    ) -> Option<Vec<u8>> {
        let options = ExportOptions::new(access);
        let result = scope.block_on_named("Export portal file transfer", async {
            let deadline = Instant::now() + timeout;
            export_files_in_bounded(scope, paths, options, Some(deadline)).await
        });
        match result {
            Ok(Ok(key)) => Some(key.into_bytes()),
            Ok(Err(error)) => {
                tracing::debug!(%error, count = paths.len(), "lazy portal file transfer export declined");
                None
            }
            Err(error) => {
                tracing::debug!(%error, count = paths.len(), "lazy portal file transfer export rejected by scope");
                None
            }
        }
    }

    /// Returns `true` when every local `path` is visible on this host filesystem (without
    /// following symlinks).
    #[must_use]
    pub fn all_paths_accessible(paths: &[PathBuf]) -> bool {
        !paths.is_empty()
            && paths
                .iter()
                .all(|path| std::fs::symlink_metadata(path).is_ok())
    }

    #[cfg(test)]
    pub(super) fn is_fd_valid(path: &std::path::Path) -> bool {
        open_path_fds(&[path.to_path_buf()]).is_ok()
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub use unix_portal::{
    all_paths_accessible, export_files, export_files_blocking, export_files_in, retrieve_files,
};

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
/// Exports local files through `org.freedesktop.portal.FileTransfer` (unsupported on this OS).
///
/// # Errors
/// Always returns [`Error::UnsupportedPlatform`].
pub async fn export_files_in(
    _scope: &crate::service::task_manager::Scope,
    _paths: &[PathBuf],
    _options: ExportOptions,
) -> Result<String, Error> {
    Err(Error::UnsupportedPlatform)
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
/// Exports local files through `org.freedesktop.portal.FileTransfer` (unsupported on this OS).
///
/// # Errors
/// Always returns [`Error::UnsupportedPlatform`].
pub async fn export_files(_paths: &[PathBuf], _options: ExportOptions) -> Result<String, Error> {
    Err(Error::UnsupportedPlatform)
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
/// Retrieves exported file paths for a portal transfer key (unsupported on this OS).
///
/// # Errors
/// Always returns [`Error::UnsupportedPlatform`].
pub async fn retrieve_files(_key: &str) -> Result<Vec<PathBuf>, Error> {
    Err(Error::UnsupportedPlatform)
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
/// Blocking bridge for lazy portal export (always returns `None` on non-Linux/FreeBSD).
#[must_use]
pub fn export_files_blocking(
    _scope: &crate::service::task_manager::Scope,
    _paths: &[PathBuf],
    _access: TransferAccess,
    _timeout: Duration,
) -> Option<Vec<u8>> {
    None
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
/// Returns `true` when every local `path` is visible on this host filesystem.
#[must_use]
pub fn all_paths_accessible(paths: &[PathBuf]) -> bool {
    !paths.is_empty()
        && paths
            .iter()
            .all(|path| std::fs::symlink_metadata(path).is_ok())
}

#[cfg(test)]
mod tests;
