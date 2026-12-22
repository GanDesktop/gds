//! O(1) central-directory ZIP indexing with legacy GB18030/GBK name decoding.

use std::{fs::File, io::BufReader, path::Path, time::SystemTime};

use tokio_util::sync::CancellationToken;
use zip::{CompressionMethod, ZipArchive, read::ZipFileEntry, result::ZipError};

use super::check_cancelled;
use crate::service::archive::{
    address::ArchivePath,
    error::Error,
    format::ArchiveFormat,
    index::{ArchiveIndex, EntryKind, EntryMeta, FileFingerprint, IndexBuilder, IndexLimits},
};

const UTF8_FLAG_BIT: u16 = 1 << 11;

pub(crate) fn index(
    path: &Path,
    fingerprint: FileFingerprint,
    limits: IndexLimits,
    cancel: &CancellationToken,
) -> Result<ArchiveIndex, Error> {
    let file = File::open(path)?;
    let archive = ZipArchive::new(BufReader::new(file)).map_err(map_zip_error)?;
    if archive.len() > limits.max_entries {
        return Err(Error::LimitExceeded(format!(
            "archive exceeds {} entries",
            limits.max_entries
        )));
    }

    let mut builder =
        IndexBuilder::new(path.to_path_buf(), ArchiveFormat::Zip, fingerprint, limits);
    for idx in 0..archive.len() {
        check_cancelled(cancel)?;
        let entry = archive.by_index_data(idx).map_err(map_zip_error)?;
        let raw_name = decode_entry_name(&entry);
        let inner_path = ArchivePath::sanitize_entry(&raw_name)?;
        if inner_path.is_root() {
            continue;
        }
        let kind = if entry.is_dir() {
            EntryKind::Directory
        } else if entry.is_symlink() {
            EntryKind::SymbolicLink
        } else {
            EntryKind::File
        };
        let modified = entry
            .last_modified()
            .and_then(|dt| time::PrimitiveDateTime::try_from(dt).ok())
            .map(|p| SystemTime::from(p.assume_utc()));
        let name = inner_path.file_name().unwrap_or_default().to_owned();
        let meta = EntryMeta {
            name,
            inner_path,
            kind,
            size: (kind != EntryKind::Directory).then_some(entry.size()),
            compressed_size: (kind != EntryKind::Directory).then_some(entry.compressed_size()),
            modified,
            encrypted: entry.encrypted(),
            symlink_target: None,
            compression_method: Some(compression_label(entry.compression()).to_owned()),
        };
        builder.push(meta)?;
    }

    Ok(builder.finish())
}

pub(crate) fn decode_entry_name(entry: &ZipFileEntry<'_>) -> String {
    let raw = entry.name_raw();
    let is_utf8 = entry.flags().as_u16() & UTF8_FLAG_BIT != 0;
    if is_utf8 {
        return String::from_utf8_lossy(raw).into_owned();
    }
    if let Ok(utf8) = std::str::from_utf8(raw) {
        return utf8.to_owned();
    }
    if let Some(decoded) =
        encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(raw)
    {
        return decoded.into_owned();
    }
    entry
        .name()
        .map(std::borrow::Cow::into_owned)
        .unwrap_or_else(|_| String::from_utf8_lossy(raw).into_owned())
}

pub(crate) fn map_zip_error(err: ZipError) -> Error {
    match err {
        ZipError::Io(io_err) => Error::Io(io_err),
        ZipError::InvalidPassword => Error::WrongPassword,
        ZipError::UnsupportedArchive(msg) if msg == ZipError::PASSWORD_REQUIRED => {
            Error::PasswordRequired
        }
        ZipError::FileNotFound => Error::EntryNotFound("entry missing in zip archive".to_owned()),
        other => Error::InvalidArchive(other.to_string()),
    }
}

fn compression_label(method: CompressionMethod) -> &'static str {
    match method {
        CompressionMethod::Stored => "Store",
        CompressionMethod::Deflated => "Deflate",
        CompressionMethod::Deflate64 => "Deflate64",
        CompressionMethod::Bzip2 => "BZip2",
        CompressionMethod::Zstd => "Zstd",
        CompressionMethod::Lzma => "LZMA",
        CompressionMethod::Xz => "XZ",
        CompressionMethod::Ppmd => "PPMd",
        CompressionMethod::Aes => "AES",
        _ => "Unknown",
    }
}
