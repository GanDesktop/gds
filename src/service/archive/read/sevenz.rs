//! 7z archive indexing with encrypted-header detection.

use std::{fs::File, io::BufReader, path::Path};

use sevenz_rust2::{Archive, Error as SevenzError, Password};
use tokio_util::sync::CancellationToken;

use super::check_cancelled;
use crate::service::archive::{
    address::ArchivePath,
    error::Error,
    format::ArchiveFormat,
    index::{ArchiveIndex, EntryKind, EntryMeta, FileFingerprint, IndexBuilder, IndexLimits},
};

pub(crate) fn index(
    path: &Path,
    password: Option<&str>,
    fingerprint: FileFingerprint,
    limits: IndexLimits,
    cancel: &CancellationToken,
) -> Result<ArchiveIndex, Error> {
    check_cancelled(cancel)?;
    let file = File::open(path)?;
    let has_password = password.is_some_and(|p| !p.is_empty());
    let pw = password.map_or_else(Password::empty, Password::new);
    let archive = Archive::read(&mut BufReader::new(file), &pw)
        .map_err(|err| map_sevenz_error(err, has_password))?;

    if archive.files.len() > limits.max_entries {
        return Err(Error::LimitExceeded(format!(
            "archive exceeds {} entries",
            limits.max_entries
        )));
    }

    let mut builder = IndexBuilder::new(
        path.to_path_buf(),
        ArchiveFormat::SevenZ,
        fingerprint,
        limits,
    );
    for (idx, entry) in archive.files.iter().enumerate() {
        check_cancelled(cancel)?;
        if entry.is_anti_item {
            continue;
        }
        let inner_path = ArchivePath::sanitize_entry(&entry.name)?;
        if inner_path.is_root() {
            continue;
        }
        let kind = if entry.is_directory {
            EntryKind::Directory
        } else {
            EntryKind::File
        };
        let modified = entry
            .has_last_modified_date
            .then(|| nt_time_to_system_time(entry.last_modified_date().into()))
            .flatten();
        let encrypted = archive.is_file_encrypted(idx);
        let name = inner_path.file_name().unwrap_or_default().to_owned();
        builder.push(EntryMeta {
            name,
            inner_path,
            kind,
            size: (kind == EntryKind::File).then_some(entry.size),
            compressed_size: (kind == EntryKind::File && entry.compressed_size > 0)
                .then_some(entry.compressed_size),
            modified,
            encrypted,
            symlink_target: None,
            compression_method: None,
        })?;
    }
    if archive.is_solid && builder_has_encrypted(&archive) {
        builder.mark_encrypted();
    }

    Ok(builder.finish())
}

pub(crate) fn map_sevenz_error(err: SevenzError, has_password: bool) -> Error {
    match err {
        SevenzError::PasswordRequired => {
            if has_password {
                Error::WrongPassword
            } else {
                Error::PasswordRequired
            }
        }
        SevenzError::MaybeBadPassword(_) => {
            if has_password {
                Error::WrongPassword
            } else {
                Error::PasswordRequired
            }
        }
        SevenzError::ChecksumVerificationFailed | SevenzError::NextHeaderCrcMismatch
            if has_password =>
        {
            Error::WrongPassword
        }
        SevenzError::BadTerminatedHeader(_)
        | SevenzError::BadTerminatedStreamsInfo(_)
        | SevenzError::BadTerminatedUnpackInfo
        | SevenzError::BadTerminatedPackInfo(_)
        | SevenzError::BadTerminatedSubStreamsInfo
            if has_password =>
        {
            Error::WrongPassword
        }
        SevenzError::Io(io_err, _) => Error::Io(io_err),
        SevenzError::FileOpen(io_err, _) => Error::Io(io_err),
        SevenzError::FileNotFound => Error::EntryNotFound("entry missing in 7z archive".to_owned()),
        SevenzError::EntryLimitExceeded { max, actual } => {
            Error::LimitExceeded(format!("7z entries {actual} exceed limit {max}"))
        }
        SevenzError::TotalSizeLimitExceeded { max, actual } => {
            Error::LimitExceeded(format!("7z size {actual} exceeds limit {max}"))
        }
        other => Error::InvalidArchive(other.to_string()),
    }
}

fn builder_has_encrypted(archive: &Archive) -> bool {
    (0..archive.files.len()).any(|i| archive.is_file_encrypted(i))
}

fn nt_time_to_system_time(ticks: u64) -> Option<std::time::SystemTime> {
    const TICKS_PER_SEC: u64 = 10_000_000;
    const NT_TO_UNIX_EPOCH_SECS: u64 = 11_644_473_600;
    let secs = ticks / TICKS_PER_SEC;
    let nanos = u32::try_from((ticks % TICKS_PER_SEC) * 100).ok()?;
    let unix_epoch = std::time::UNIX_EPOCH;
    if secs >= NT_TO_UNIX_EPOCH_SECS {
        unix_epoch.checked_add(std::time::Duration::new(
            secs - NT_TO_UNIX_EPOCH_SECS,
            nanos,
        ))
    } else {
        unix_epoch
            .checked_sub(std::time::Duration::new(NT_TO_UNIX_EPOCH_SECS - secs, 0))
            .and_then(|t| t.checked_add(std::time::Duration::from_nanos(u64::from(nanos))))
    }
}
