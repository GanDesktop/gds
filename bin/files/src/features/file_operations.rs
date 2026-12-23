//! File mutations, immutable batches and operation history.
mod api;
pub(crate) mod archive;
pub(crate) mod history;
pub(crate) mod names;
pub(crate) mod paste;
pub(crate) mod preview;
pub(crate) mod recycle;
pub(crate) mod remote;
mod snapshot;
pub(crate) mod transfer;

#[cfg(unix)]
pub(crate) mod ownership;
#[cfg(unix)]
pub(crate) mod permissions;

#[cfg(unix)]
pub(crate) use api::symlink;
pub(crate) use api::{Batch, Error, Kind, new_folder, rename, templates};
#[allow(unused_imports)] // Re-exported as Wave 2 preview API surface.
pub(crate) use preview::{PreviewDir, PreviewDirGuard, PreviewSession, PreviewStore};

enum ReadOutcome {
    Bytes(usize),
    Cancelled,
}

/// Read into `buffer`, retrying `EINTR` while checking cancellation on every attempt.
fn read_interruptible(
    reader: &mut impl std::io::Read,
    buffer: &mut [u8],
    cancel: &tokio_util::sync::CancellationToken,
) -> std::io::Result<ReadOutcome> {
    loop {
        if cancel.is_cancelled() {
            return Ok(ReadOutcome::Cancelled);
        }
        match reader.read(buffer) {
            Ok(count) => return Ok(ReadOutcome::Bytes(count)),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

/// Canonicalize `path`'s parent directory while keeping its final component untouched so leaf
/// symbolic links are never dereferenced.
///
/// Returns `Ok(None)` when `path` has no parent or no final file name (for example `/` or `..`).
pub(crate) fn canonicalize_parent_join_leaf(
    path: &std::path::Path,
) -> std::io::Result<Option<std::path::PathBuf>> {
    let (Some(parent), Some(leaf)) = (path.parent(), path.file_name()) else {
        return Ok(None);
    };
    let parent = if parent.as_os_str().is_empty() {
        std::path::Path::new(".")
    } else {
        parent
    };
    Ok(Some(parent.canonicalize()?.join(leaf)))
}

/// Async counterpart to [`canonicalize_parent_join_leaf`].
pub(crate) async fn canonicalize_parent_join_leaf_async(
    path: &std::path::Path,
) -> std::io::Result<Option<std::path::PathBuf>> {
    let (Some(parent), Some(leaf)) = (path.parent(), path.file_name()) else {
        return Ok(None);
    };
    let parent = if parent.as_os_str().is_empty() {
        std::path::Path::new(".")
    } else {
        parent
    };
    Ok(Some(tokio::fs::canonicalize(parent).await?.join(leaf)))
}

/// Check whether placing `source` into `destination_dir` would put a real directory into itself
/// or one of its descendants, without dereferencing a leaf symbolic link at `source`.
pub(crate) async fn is_local_dir_into_self_async(
    source: &std::path::Path,
    destination_dir: &std::path::Path,
) -> std::io::Result<bool> {
    let canonical_source = match canonicalize_parent_join_leaf_async(source).await? {
        Some(path) => path,
        None => tokio::fs::canonicalize(source).await?,
    };
    let metadata = tokio::fs::symlink_metadata(&canonical_source).await?;
    if !metadata.is_dir() {
        return Ok(false);
    }
    let canonical_dest = tokio::fs::canonicalize(destination_dir).await?;
    Ok(canonical_dest.starts_with(&canonical_source))
}

/// Atomically rename `source` to `destination` without replacing an existing target
/// via `renameat2(..., RENAME_NOREPLACE)` / FreeBSD `renameat_with(..., NOREPLACE)`.
///
/// # Errors
/// Returns the raw kernel [`rustix::io::Errno`]. Never falls back to a replacing rename.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn rename_no_replace(
    source: &std::path::Path,
    destination: &std::path::Path,
) -> Result<(), rustix::io::Errno> {
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        source,
        rustix::fs::CWD,
        destination,
        rustix::fs::RenameFlags::NOREPLACE,
    )
}

/// Ensure a private staging or preview directory tree is owner-accessible (`0o700` on Unix)
/// so recursive deletion succeeds without following symbolic links.
fn make_tree_removable(path: &std::path::Path) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = metadata.permissions().mode();
            if (mode & 0o700) != 0o700 {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode | 0o700))?;
            }
        }
        for entry in std::fs::read_dir(path)? {
            make_tree_removable(&entry?.path())?;
        }
    }
    Ok(())
}
