//! Streaming TAR and compressed-TAR indexing and decoder construction.

use std::{
    fs::File,
    io::{BufReader, Read},
    path::Path,
    time::{Duration, UNIX_EPOCH},
};

use bzip2::read::MultiBzDecoder;
use flate2::read::MultiGzDecoder;
use lzma_rust2::XzReader;
use tar::{Archive, EntryType};
use tokio_util::sync::CancellationToken;
use zstd::stream::read::Decoder as ZstdDecoder;

use super::check_cancelled;
use crate::service::archive::{
    address::ArchivePath,
    error::Error,
    format::ArchiveFormat,
    index::{ArchiveIndex, EntryKind, EntryMeta, FileFingerprint, IndexBuilder, IndexLimits},
};

const IO_BUF_BYTES: usize = 64 * 1024;

pub(crate) fn open_tar_reader(path: &Path, format: ArchiveFormat) -> Result<Box<dyn Read>, Error> {
    let file = BufReader::with_capacity(IO_BUF_BYTES, File::open(path)?);
    let reader: Box<dyn Read> = match format {
        ArchiveFormat::Tar => Box::new(file),
        ArchiveFormat::TarGz => Box::new(MultiGzDecoder::new(file)),
        ArchiveFormat::TarBz2 => Box::new(MultiBzDecoder::new(file)),
        ArchiveFormat::TarXz => Box::new(XzReader::new(file, true)),
        ArchiveFormat::TarZst => Box::new(ZstdDecoder::new(file)?),
        other => {
            return Err(Error::UnsupportedFormat(format!(
                "expected tar format, got {other:?}"
            )));
        }
    };
    Ok(reader)
}

pub(crate) fn index(
    path: &Path,
    format: ArchiveFormat,
    fingerprint: FileFingerprint,
    limits: IndexLimits,
    cancel: &CancellationToken,
) -> Result<ArchiveIndex, Error> {
    let mut builder = IndexBuilder::new(path.to_path_buf(), format, fingerprint, limits);
    let method = compression_label(format);

    if format == ArchiveFormat::Tar {
        let file = BufReader::with_capacity(IO_BUF_BYTES, File::open(path)?);
        let mut archive = Archive::new(file);
        let entries = archive
            .entries_with_seek()
            .map_err(|err| Error::InvalidArchive(err.to_string()))?;
        index_entries(entries, &mut builder, method, cancel)?;
    } else {
        let reader = open_tar_reader(path, format)?;
        let mut archive = Archive::new(reader);
        let entries = archive
            .entries()
            .map_err(|err| Error::InvalidArchive(err.to_string()))?;
        index_entries(entries, &mut builder, method, cancel)?;
    }

    Ok(builder.finish())
}

fn index_entries<R: Read>(
    entries: tar::Entries<'_, R>,
    builder: &mut IndexBuilder,
    method: Option<&'static str>,
    cancel: &CancellationToken,
) -> Result<(), Error> {
    for entry_res in entries {
        check_cancelled(cancel)?;
        let entry = entry_res.map_err(|err| Error::InvalidArchive(err.to_string()))?;
        let raw_path = entry
            .path()
            .map_err(|err| Error::InvalidArchive(err.to_string()))?;
        let raw_str = raw_path.to_string_lossy();
        let inner_path = ArchivePath::sanitize_entry(&raw_str)?;
        if inner_path.is_root() {
            continue;
        }
        let kind = entry_kind(entry.header().entry_type());
        let size = (kind == EntryKind::File)
            .then(|| entry.header().size().ok())
            .flatten();
        let modified = entry
            .header()
            .mtime()
            .ok()
            .filter(|&secs| secs > 0)
            .and_then(|secs| UNIX_EPOCH.checked_add(Duration::from_secs(secs)));
        let symlink_target = if kind == EntryKind::SymbolicLink {
            entry
                .link_name()
                .ok()
                .flatten()
                .map(|p| p.to_string_lossy().into_owned())
        } else {
            None
        };
        let name = inner_path.file_name().unwrap_or_default().to_owned();
        builder.push(EntryMeta {
            name,
            inner_path,
            kind,
            size,
            compressed_size: None,
            modified,
            encrypted: false,
            symlink_target,
            compression_method: method.map(str::to_owned),
        })?;
    }
    Ok(())
}

pub(crate) fn entry_kind(entry_type: EntryType) -> EntryKind {
    match entry_type {
        EntryType::Directory => EntryKind::Directory,
        EntryType::Regular | EntryType::Continuous | EntryType::GNUSparse => EntryKind::File,
        EntryType::Symlink => EntryKind::SymbolicLink,
        _ => EntryKind::Other,
    }
}

fn compression_label(format: ArchiveFormat) -> Option<&'static str> {
    match format {
        ArchiveFormat::Tar => None,
        ArchiveFormat::TarGz => Some("GZip"),
        ArchiveFormat::TarBz2 => Some("BZip2"),
        ArchiveFormat::TarXz => Some("XZ"),
        ArchiveFormat::TarZst => Some("Zstd"),
        _ => None,
    }
}
