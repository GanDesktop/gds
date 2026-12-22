//! Archive indexing entry points and format-specific reader modules.

pub(crate) mod sevenz;
pub(crate) mod single;
pub(crate) mod tar;
pub(crate) mod zip;

use std::path::Path;

use tokio_util::sync::CancellationToken;

use super::{
    error::Error,
    format::{ArchiveFormat, detect_format},
    index::{ArchiveIndex, FileFingerprint, IndexLimits},
};

/// Indexes an archive at `path` using default [`IndexLimits`].
///
/// # Errors
/// Returns an error if the format is unsupported, the archive is unreadable or
/// corrupt, headers are encrypted without a valid password, safety limits are
/// exceeded, or `cancel` is triggered.
pub fn index_archive(
    path: &Path,
    password: Option<&str>,
    cancel: &CancellationToken,
) -> Result<ArchiveIndex, Error> {
    index_archive_with_limits(path, password, IndexLimits::default(), cancel)
}

/// Indexes an archive at `path` with explicit [`IndexLimits`].
///
/// # Errors
/// Returns an error if the format is unsupported, the archive is unreadable or
/// corrupt, headers are encrypted without a valid password, safety limits are
/// exceeded, or `cancel` is triggered.
pub fn index_archive_with_limits(
    path: &Path,
    password: Option<&str>,
    limits: IndexLimits,
    cancel: &CancellationToken,
) -> Result<ArchiveIndex, Error> {
    check_cancelled(cancel)?;
    let Some(format) = detect_format(path)? else {
        return Err(Error::UnsupportedFormat(path.display().to_string()));
    };
    let fingerprint = FileFingerprint::from_path(path)?;
    match format {
        ArchiveFormat::Zip => zip::index(path, fingerprint, limits, cancel),
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarZst => tar::index(path, format, fingerprint, limits, cancel),
        ArchiveFormat::SevenZ => sevenz::index(path, password, fingerprint, limits, cancel),
        ArchiveFormat::SingleGz
        | ArchiveFormat::SingleBz2
        | ArchiveFormat::SingleXz
        | ArchiveFormat::SingleZst => single::index(path, format, fingerprint, cancel),
    }
}

pub(crate) fn check_cancelled(cancel: &CancellationToken) -> Result<(), Error> {
    if cancel.is_cancelled() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}
