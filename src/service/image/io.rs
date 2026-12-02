//! Atomic image saving with optimistic FileStamp concurrency checks and xattr preservation.
//!
//! Saves rely solely on same-filesystem temporary files renamed atomically over the target,
//! avoiding `.lock` sidecar files in photo folders.

#[cfg(test)]
mod tests;

use std::{fs, io::Write as _, path::Path};

use crate::persistence::{
    self,
    regular_file::{self, SymlinkPolicy},
};

use super::{Error, source::FileStamp};

/// Write policy controlling whether an existing destination may be overwritten.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveMode {
    /// Overwrites an existing file only if no external writer changed its [`FileStamp`].
    Overwrite { expected: Option<FileStamp> },
    /// Writes to a new user-selected destination (or replaces it intentionally).
    SaveAs,
}

/// Atomically writes `bytes` to `path` via a same-directory temporary file rename.
///
/// Rejects symbolic links and read-only destinations, detects external modifications via
/// [`FileStamp`] in [`SaveMode::Overwrite`], and preserves permissions and Linux
/// `user.xdg.tags` extended attributes across atomic replacement.
///
/// # Errors
/// Returns [`Error::Symlink`], [`Error::ReadOnly`], [`Error::ExternalConflict`], or [`Error::Io`].
pub fn atomic_save(path: &Path, bytes: &[u8], mode: SaveMode) -> Result<FileStamp, Error> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    if let Some(meta) = inspect_existing(path)? {
        validate_destination_meta(path, &meta, &mode)?;
    } else if let SaveMode::Overwrite { expected: Some(_) } = mode {
        return Err(Error::ExternalConflict(path.to_path_buf()));
    }

    let existing = open_existing_no_follow(path)?;
    if let (
        Some((file, meta)),
        SaveMode::Overwrite {
            expected: Some(exp),
        },
    ) = (&existing, &mode)
    {
        let actual = FileStamp::from_metadata(path, meta)?;
        if actual != *exp {
            return Err(Error::ExternalConflict(path.to_path_buf()));
        }
        let _ = file;
    }

    let mut temp = create_umask_temp(parent, path)?;
    temp.write_all(bytes)
        .map_err(|source| Error::io(Some(path.to_path_buf()), source))?;

    if let Some((source_file, source_meta)) = &existing {
        temp.as_file()
            .set_permissions(source_meta.permissions())
            .map_err(|source| Error::io(Some(path.to_path_buf()), source))?;
        #[cfg(target_os = "linux")]
        crate::service::file_tags::copy_from(source_file, temp.path())
            .map_err(|source| Error::io(Some(path.to_path_buf()), source))?;
        #[cfg(not(target_os = "linux"))]
        let _ = source_file;
    }

    temp.as_file()
        .sync_all()
        .map_err(|source| Error::io(Some(path.to_path_buf()), source))?;

    if let Some(meta) = inspect_existing(path)? {
        validate_destination_meta(path, &meta, &mode)?;
    } else if let SaveMode::Overwrite { expected: Some(_) } = mode {
        return Err(Error::ExternalConflict(path.to_path_buf()));
    }

    temp.persist(path)
        .map_err(|err| Error::io(Some(path.to_path_buf()), err.error))?;

    if let Ok(dir) = fs::File::open(parent) {
        let _ = dir.sync_all();
    }

    FileStamp::capture(path)
}

fn inspect_existing(path: &Path) -> Result<Option<fs::Metadata>, Error> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(Error::io(Some(path.to_path_buf()), err)),
    }
}

fn validate_destination_meta(
    path: &Path,
    meta: &fs::Metadata,
    mode: &SaveMode,
) -> Result<(), Error> {
    if meta.file_type().is_symlink() {
        return Err(Error::Symlink(path.to_path_buf()));
    }
    if !meta.is_file() {
        return Err(Error::io(
            Some(path.to_path_buf()),
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "destination is not a regular file",
            ),
        ));
    }
    check_writable(path, meta)?;
    if let SaveMode::Overwrite {
        expected: Some(exp),
    } = mode
    {
        let current = FileStamp::from_metadata(path, meta)?;
        if current != *exp {
            return Err(Error::ExternalConflict(path.to_path_buf()));
        }
    }
    Ok(())
}

/// Opens an existing file for bounded reading: uses `O_NOFOLLOW` first to capture a zero-TOCTOU
/// [`FileStamp`] on regular files, falling back on `ELOOP` to following the symlink without a
/// [`FileStamp`] so symlinked regular images still open while FIFOs/non-regular targets reject.
pub(crate) fn open_for_read(
    path: &Path,
) -> Result<(fs::File, fs::Metadata, Option<FileStamp>), Error> {
    match open_regular_fd(path, SymlinkPolicy::Reject) {
        Ok(Some((file, meta))) => {
            let stamp = Some(FileStamp::from_metadata(path, &meta)?);
            Ok((file, meta, stamp))
        }
        Ok(None) => Err(Error::io(
            Some(path.to_path_buf()),
            std::io::Error::from(std::io::ErrorKind::NotFound),
        )),
        Err(Error::Symlink(_)) => {
            let Some((file, meta)) = open_regular_fd(path, SymlinkPolicy::Follow)? else {
                return Err(Error::io(
                    Some(path.to_path_buf()),
                    std::io::Error::from(std::io::ErrorKind::NotFound),
                ));
            };
            Ok((file, meta, None))
        }
        Err(err) => Err(err),
    }
}

/// Opens an existing non-symlink regular file without following symlinks or blocking on FIFOs.
pub(crate) fn open_existing_no_follow(
    path: &Path,
) -> Result<Option<(fs::File, fs::Metadata)>, Error> {
    open_regular_fd(path, SymlinkPolicy::Reject)
}

fn open_regular_fd(
    path: &Path,
    policy: SymlinkPolicy,
) -> Result<Option<(fs::File, fs::Metadata)>, Error> {
    match regular_file::open(path, policy) {
        Ok(opened) => Ok(Some((opened.file, opened.metadata))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) if policy == SymlinkPolicy::Reject && is_symlink_open_error(path, &err) => {
            Err(Error::Symlink(path.to_path_buf()))
        }
        Err(err) => Err(Error::io(Some(path.to_path_buf()), err)),
    }
}

fn is_symlink_open_error(path: &Path, err: &std::io::Error) -> bool {
    #[cfg(unix)]
    {
        let _ = path;
        err.raw_os_error() == Some(nix::libc::ELOOP)
    }
    #[cfg(not(unix))]
    {
        err.kind() == std::io::ErrorKind::InvalidInput
            && fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
    }
}

fn check_writable(path: &Path, metadata: &fs::Metadata) -> Result<(), Error> {
    persistence::check_writable(path, metadata).map_err(|err| match err {
        persistence::Error::ReadOnly(path) => Error::ReadOnly(path),
        persistence::Error::Io { path, source } => Error::io(Some(path), source),
        other => Error::io(Some(path.to_path_buf()), std::io::Error::other(other)),
    })
}

fn create_umask_temp(parent: &Path, target: &Path) -> Result<tempfile::NamedTempFile, Error> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    builder
        .tempfile_in(parent)
        .map_err(|source| Error::io(Some(target.to_path_buf()), source))
}
