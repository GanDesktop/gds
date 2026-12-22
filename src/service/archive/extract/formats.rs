//! Format-specific extraction loops for ZIP, TAR, 7z, and single-file streams.

use std::{
    fs::File,
    io::BufReader,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use sevenz_rust2::{ArchiveReader, EntryDecision, Password};
use tokio_util::sync::CancellationToken;
use zip::ZipArchive;

use super::{
    ExtractState,
    conflict::IncomingMeta,
    safety::{read_symlink_target, write_single_stream},
};
use crate::service::archive::{
    address::ArchivePath,
    error::Error,
    format::ArchiveFormat,
    index::FileFingerprint,
    read::{check_cancelled, sevenz, single, tar, zip as zip_reader},
};

pub(super) fn extract_all_zip(
    archive_path: &Path,
    state: &mut ExtractState<'_, '_>,
) -> Result<(), Error> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(BufReader::new(file)).map_err(zip_reader::map_zip_error)?;
    if state.filter.is_none() {
        state.entries_total = archive.len();
    }
    let mut total_bytes = 0u64;
    let mut matched_total = 0usize;
    for idx in 0..archive.len() {
        if state.cancel.is_cancelled() {
            state.report.cancelled = true;
            return Ok(());
        }
        let header = archive
            .by_index_data(idx)
            .map_err(zip_reader::map_zip_error)?;
        let decoded = zip_reader::decode_entry_name(&header);
        if state.map_target(&decoded)?.is_some() {
            matched_total += 1;
            if !header.is_dir() && !header.is_symlink() {
                total_bytes = total_bytes.saturating_add(header.size());
            }
        }
    }
    state.bytes_total = Some(total_bytes);
    state.check_destination_space()?;

    let mut matched_seen = 0usize;
    for idx in 0..archive.len() {
        if state.cancel.is_cancelled() {
            state.report.cancelled = true;
            return Ok(());
        }
        let header = archive
            .by_index_data(idx)
            .map_err(zip_reader::map_zip_error)?;
        let decoded = zip_reader::decode_entry_name(&header);
        let Some((inner, rel)) = state.map_target(&decoded)? else {
            continue;
        };
        matched_seen += 1;
        state.remaining_entries = matched_total.saturating_sub(matched_seen);
        let is_dir = header.is_dir();
        let is_symlink = header.is_symlink();
        let is_encrypted = header.encrypted();
        let unix_mode = header.unix_mode();
        let meta = IncomingMeta {
            size: (!is_dir).then_some(header.size()),
            modified: header
                .last_modified()
                .and_then(|dt| time::PrimitiveDateTime::try_from(dt).ok())
                .map(|p| SystemTime::from(p.assume_utc())),
        };
        drop(header);

        if state.is_skipped_entry(&rel) {
            state.skip_entry(inner);
            continue;
        }
        if is_dir {
            if !state.write_dir(inner, rel, meta)? {
                return Ok(());
            }
            continue;
        }
        if is_encrypted && state.options.password.is_none() {
            return Err(Error::PasswordRequired);
        }

        let mut entry = open_zip_entry(
            &mut archive,
            idx,
            state.options.password.as_deref(),
            is_encrypted,
        )?;
        if is_symlink {
            let link_target = read_symlink_target(&mut entry)?;
            if !state.write_symlink(inner, rel, meta, &link_target)? {
                return Ok(());
            }
        } else if !state.write_file(inner, rel, meta, &mut entry, unix_mode)? {
            return Ok(());
        }
    }
    Ok(())
}

pub(super) fn extract_single_zip(
    archive_path: &Path,
    entry_path: &ArchivePath,
    dest_file: &Path,
    password: Option<&str>,
    max_bytes: u64,
    cancel: &CancellationToken,
) -> Result<u64, Error> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(BufReader::new(file)).map_err(zip_reader::map_zip_error)?;
    let mut found = None;
    for idx in 0..archive.len() {
        check_cancelled(cancel)?;
        let header = archive
            .by_index_data(idx)
            .map_err(zip_reader::map_zip_error)?;
        let decoded = zip_reader::decode_entry_name(&header);
        let sanitized = ArchivePath::sanitize_entry(&decoded)?;
        if &sanitized == entry_path {
            if header.is_dir() {
                return Err(Error::InvalidArchive(
                    "cannot extract directory as file".to_owned(),
                ));
            }
            if header.is_symlink() {
                return Err(Error::InvalidArchive(
                    "cannot extract symlink as file".to_owned(),
                ));
            }
            found = Some((idx, header.encrypted()));
            break;
        }
    }
    let Some((idx, is_encrypted)) = found else {
        return Err(Error::EntryNotFound(entry_path.to_string()));
    };
    if is_encrypted && password.is_none() {
        return Err(Error::PasswordRequired);
    }
    let mut entry = open_zip_entry(&mut archive, idx, password, is_encrypted)?;
    write_single_stream(&mut entry, dest_file, max_bytes, cancel)
}

fn open_zip_entry<'a>(
    archive: &'a mut ZipArchive<BufReader<File>>,
    idx: usize,
    password: Option<&str>,
    is_encrypted: bool,
) -> Result<zip::read::ZipFile<'a, BufReader<File>>, Error> {
    let res = match (is_encrypted, password) {
        (true, Some(pw)) => archive.by_index_decrypt(idx, pw.as_bytes()),
        (true, None) => return Err(Error::PasswordRequired),
        (false, _) => archive.by_index(idx),
    };
    res.map_err(zip_reader::map_zip_error)
}

pub(super) fn extract_all_tar(
    archive_path: &Path,
    format: ArchiveFormat,
    state: &mut ExtractState<'_, '_>,
) -> Result<(), Error> {
    let reader = tar::open_tar_reader(archive_path, format)?;
    let mut archive = ::tar::Archive::new(reader);
    let entries = archive
        .entries()
        .map_err(|err| Error::InvalidArchive(err.to_string()))?;

    for entry_res in entries {
        if state.cancel.is_cancelled() {
            state.report.cancelled = true;
            return Ok(());
        }
        let mut entry = entry_res.map_err(|err| Error::InvalidArchive(err.to_string()))?;
        let raw_path = entry
            .path()
            .map_err(|err| Error::InvalidArchive(err.to_string()))?
            .to_string_lossy()
            .into_owned();
        let Some((inner, rel)) = state.map_target(&raw_path)? else {
            continue;
        };
        state.remaining_entries = 0;
        let entry_type = entry.header().entry_type();
        let unix_mode = entry.header().mode().ok();
        let is_regular = matches!(
            entry_type,
            ::tar::EntryType::Regular | ::tar::EntryType::Continuous | ::tar::EntryType::GNUSparse
        );
        let meta = IncomingMeta {
            size: is_regular.then(|| entry.header().size().ok()).flatten(),
            modified: entry
                .header()
                .mtime()
                .ok()
                .filter(|&secs| secs > 0)
                .and_then(|secs| UNIX_EPOCH.checked_add(Duration::from_secs(secs))),
        };
        if entry_type == ::tar::EntryType::Directory {
            if !state.write_dir(inner, rel, meta)? {
                return Ok(());
            }
        } else if entry_type == ::tar::EntryType::Symlink {
            let Some(link_name) = entry
                .link_name()
                .map_err(|err| Error::InvalidArchive(err.to_string()))?
            else {
                continue;
            };
            let link_str = link_name.to_string_lossy().into_owned();
            if !state.write_symlink(inner, rel, meta, &link_str)? {
                return Ok(());
            }
        } else if is_regular && !state.write_file(inner, rel, meta, &mut entry, unix_mode)? {
            return Ok(());
        }
    }
    Ok(())
}

pub(super) fn extract_single_tar(
    archive_path: &Path,
    format: ArchiveFormat,
    entry_path: &ArchivePath,
    dest_file: &Path,
    max_bytes: u64,
    cancel: &CancellationToken,
) -> Result<u64, Error> {
    let reader = tar::open_tar_reader(archive_path, format)?;
    let mut archive = ::tar::Archive::new(reader);
    let entries = archive
        .entries()
        .map_err(|err| Error::InvalidArchive(err.to_string()))?;

    for entry_res in entries {
        check_cancelled(cancel)?;
        let mut entry = entry_res.map_err(|err| Error::InvalidArchive(err.to_string()))?;
        let raw_path = entry
            .path()
            .map_err(|err| Error::InvalidArchive(err.to_string()))?
            .to_string_lossy()
            .into_owned();
        let sanitized = ArchivePath::sanitize_entry(&raw_path)?;
        if &sanitized != entry_path {
            continue;
        }
        let entry_type = entry.header().entry_type();
        if entry_type == ::tar::EntryType::Directory {
            return Err(Error::InvalidArchive(
                "cannot extract directory as file".to_owned(),
            ));
        }
        if entry_type == ::tar::EntryType::Symlink {
            return Err(Error::InvalidArchive(
                "cannot extract symlink as file".to_owned(),
            ));
        }
        return write_single_stream(&mut entry, dest_file, max_bytes, cancel);
    }
    Err(Error::EntryNotFound(entry_path.to_string()))
}

pub(super) fn extract_all_sevenz(
    archive_path: &Path,
    state: &mut ExtractState<'_, '_>,
) -> Result<(), Error> {
    let file = File::open(archive_path)?;
    let has_password = state
        .options
        .password
        .as_deref()
        .is_some_and(|p| !p.is_empty());
    let pw = state
        .options
        .password
        .as_deref()
        .map_or_else(Password::empty, Password::new);
    let mut reader = ArchiveReader::new(BufReader::new(file), pw)
        .map_err(|err| sevenz::map_sevenz_error(err, has_password))?;
    if state.filter.is_none() {
        state.entries_total = reader.archive().files.len();
    }
    let mut total_bytes = 0u64;
    let mut matched_total = 0usize;
    for entry in &reader.archive().files {
        if state.cancel.is_cancelled() {
            state.report.cancelled = true;
            return Ok(());
        }
        if entry.is_anti_item {
            continue;
        }
        if state.map_target(&entry.name)?.is_some() {
            matched_total += 1;
            if !entry.is_directory {
                total_bytes = total_bytes.saturating_add(entry.size);
            }
        }
    }
    state.bytes_total = Some(total_bytes);
    state.check_destination_space()?;

    let mut matched_seen = 0usize;
    let mut callback_error: Option<Error> = None;
    let res = reader.for_each_entries_with_decision(|entry, data| {
        if state.cancel.is_cancelled() {
            state.report.cancelled = true;
            return Ok(EntryDecision::Stop);
        }
        if entry.is_anti_item {
            return Ok(EntryDecision::Continue);
        }
        let mapped = match state.map_target(&entry.name) {
            Ok(Some(pair)) => pair,
            Ok(None) => return Ok(EntryDecision::Continue),
            Err(err) => {
                callback_error = Some(err);
                return Ok(EntryDecision::Stop);
            }
        };
        matched_seen += 1;
        state.remaining_entries = matched_total.saturating_sub(matched_seen);
        let (inner, rel) = mapped;
        let meta = IncomingMeta {
            size: (!entry.is_directory).then_some(entry.size),
            modified: entry
                .has_last_modified_date
                .then(|| nt_time_to_system_time(entry.last_modified_date().into()))
                .flatten(),
        };
        if entry.is_directory {
            match state.write_dir(inner, rel, meta) {
                Ok(true) => return Ok(EntryDecision::Continue),
                Ok(false) => return Ok(EntryDecision::Stop),
                Err(err) => {
                    callback_error = Some(err);
                    return Ok(EntryDecision::Stop);
                }
            }
        }
        match state.write_file(inner, rel, meta, data, None) {
            Ok(true) => Ok(EntryDecision::Continue),
            Ok(false) => Ok(EntryDecision::Stop),
            Err(err) => {
                callback_error = Some(err);
                Ok(EntryDecision::Stop)
            }
        }
    });

    if let Some(err) = callback_error {
        return Err(err);
    }
    res.map_err(|err| sevenz::map_sevenz_error(err, has_password))?;
    Ok(())
}

pub(super) fn extract_single_sevenz(
    archive_path: &Path,
    entry_path: &ArchivePath,
    dest_file: &Path,
    password: Option<&str>,
    max_bytes: u64,
    cancel: &CancellationToken,
) -> Result<u64, Error> {
    let file = File::open(archive_path)?;
    let has_password = password.is_some_and(|p| !p.is_empty());
    let pw = password.map_or_else(Password::empty, Password::new);
    let mut reader = ArchiveReader::new(BufReader::new(file), pw)
        .map_err(|err| sevenz::map_sevenz_error(err, has_password))?;

    let mut extracted_bytes: Option<u64> = None;
    let mut callback_error: Option<Error> = None;
    let res = reader.for_each_entries_with_decision(|entry, data| {
        if cancel.is_cancelled() {
            callback_error = Some(Error::Cancelled);
            return Ok(EntryDecision::Stop);
        }
        if entry.is_anti_item {
            return Ok(EntryDecision::Continue);
        }
        let sanitized = match ArchivePath::sanitize_entry(&entry.name) {
            Ok(p) => p,
            Err(err) => {
                callback_error = Some(err);
                return Ok(EntryDecision::Stop);
            }
        };
        if &sanitized != entry_path {
            return Ok(EntryDecision::Continue);
        }
        if entry.is_directory {
            callback_error = Some(Error::InvalidArchive(
                "cannot extract directory as file".to_owned(),
            ));
            return Ok(EntryDecision::Stop);
        }
        match write_single_stream(data, dest_file, max_bytes, cancel) {
            Ok(bytes) => {
                extracted_bytes = Some(bytes);
                Ok(EntryDecision::Stop)
            }
            Err(err) => {
                callback_error = Some(err);
                Ok(EntryDecision::Stop)
            }
        }
    });

    if let Some(err) = callback_error {
        return Err(err);
    }
    res.map_err(|err| sevenz::map_sevenz_error(err, has_password))?;
    extracted_bytes.ok_or_else(|| Error::EntryNotFound(entry_path.to_string()))
}

pub(super) fn extract_all_single(
    archive_path: &Path,
    format: ArchiveFormat,
    state: &mut ExtractState<'_, '_>,
) -> Result<(), Error> {
    let index = single::index(
        archive_path,
        format,
        FileFingerprint::from_path(archive_path)?,
        state.cancel,
    )?;
    let Some(entry) = index.top_level_entries().into_iter().next() else {
        return Ok(());
    };
    if state.filter.is_none() {
        state.entries_total = 1;
    }
    let Some((inner, rel)) = state.map_target(entry.inner_path.as_str())? else {
        return Ok(());
    };
    state.remaining_entries = 0;
    state.bytes_total = entry.size;
    state.check_destination_space()?;
    let meta = IncomingMeta {
        size: entry.size,
        modified: entry.modified,
    };
    let mut reader = single::open_single_reader(archive_path, format)?;
    let _ = state.write_file(inner, rel, meta, &mut reader, None)?;
    Ok(())
}

fn nt_time_to_system_time(ticks: u64) -> Option<SystemTime> {
    const TICKS_PER_SEC: u64 = 10_000_000;
    const NT_TO_UNIX_EPOCH_SECS: u64 = 11_644_473_600;
    let secs = ticks / TICKS_PER_SEC;
    let nanos = u32::try_from((ticks % TICKS_PER_SEC) * 100).ok()?;
    if secs >= NT_TO_UNIX_EPOCH_SECS {
        UNIX_EPOCH.checked_add(Duration::new(secs - NT_TO_UNIX_EPOCH_SECS, nanos))
    } else {
        UNIX_EPOCH
            .checked_sub(Duration::new(NT_TO_UNIX_EPOCH_SECS - secs, 0))
            .and_then(|t| t.checked_add(Duration::from_nanos(u64::from(nanos))))
    }
}

pub(super) fn extract_single_stream(
    archive_path: &Path,
    format: ArchiveFormat,
    entry_path: &ArchivePath,
    dest_file: &Path,
    max_bytes: u64,
    cancel: &CancellationToken,
) -> Result<u64, Error> {
    let index = single::index(
        archive_path,
        format,
        FileFingerprint::from_path(archive_path)?,
        cancel,
    )?;
    let Some(entry) = index.top_level_entries().into_iter().next() else {
        return Err(Error::EntryNotFound(entry_path.to_string()));
    };
    if !entry_path.is_root() && entry_path != &entry.inner_path {
        return Err(Error::EntryNotFound(entry_path.to_string()));
    }
    let mut reader = single::open_single_reader(archive_path, format)?;
    write_single_stream(&mut reader, dest_file, max_bytes, cancel)
}
