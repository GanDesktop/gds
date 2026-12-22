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
