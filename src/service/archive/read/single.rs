//! O(1) header-only indexing and streaming decompression for single-file streams.

use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use bzip2::read::MultiBzDecoder;
use flate2::read::MultiGzDecoder;
use lzma_rust2::XzReader;
use tokio_util::sync::CancellationToken;
use zstd::stream::read::Decoder as ZstdDecoder;

use super::check_cancelled;
use crate::service::archive::{
    address::ArchivePath,
    error::Error,
    format::{ArchiveFormat, strip_single_compression_ext},
    index::{ArchiveIndex, EntryKind, EntryMeta, FileFingerprint, IndexBuilder, IndexLimits},
};

const MAX_GZIP_FNAME_BYTES: usize = 4096;
const MAX_XZ_INDEX_BYTES: u64 = 64 * 1024;
const MAX_XZ_INDEX_RECORDS: u64 = 4096;
const IO_BUF_BYTES: usize = 64 * 1024;

struct SingleHeaderInfo {
    fname: Option<String>,
    modified: Option<SystemTime>,
    uncompressed_size: Option<u64>,
}

pub(crate) fn open_single_reader(
    path: &Path,
    format: ArchiveFormat,
) -> Result<Box<dyn Read>, Error> {
    let file = BufReader::with_capacity(IO_BUF_BYTES, File::open(path)?);
    let reader: Box<dyn Read> = match format {
        ArchiveFormat::SingleGz => Box::new(MultiGzDecoder::new(file)),
        ArchiveFormat::SingleBz2 => Box::new(MultiBzDecoder::new(file)),
        ArchiveFormat::SingleXz => Box::new(XzReader::new(file, true)),
        ArchiveFormat::SingleZst => Box::new(ZstdDecoder::new(file)?),
        other => {
            return Err(Error::UnsupportedFormat(format!(
                "expected single-file compressed format, got {other:?}"
            )));
        }
    };
    Ok(reader)
}

pub(crate) fn index(
    path: &Path,
    format: ArchiveFormat,
    fingerprint: FileFingerprint,
    cancel: &CancellationToken,
) -> Result<ArchiveIndex, Error> {
    check_cancelled(cancel)?;
    let mut file = File::open(path)?;
    let info = match format {
        ArchiveFormat::SingleGz => read_gzip_header(&mut file)?,
        ArchiveFormat::SingleBz2 => read_bzip2_header(&mut file)?,
        ArchiveFormat::SingleXz => read_xz_header_and_footer(&mut file, fingerprint.len)?,
        ArchiveFormat::SingleZst => read_zstd_header(&mut file)?,
        other => {
            return Err(Error::UnsupportedFormat(format!(
                "expected single-file compressed format, got {other:?}"
            )));
        }
    };

    let fallback_name = path.file_name().map_or_else(
        || "file".to_owned(),
        |os_name| strip_single_compression_ext(os_name, format),
    );
    let entry_name = info
        .fname
        .and_then(|raw| ArchivePath::sanitize_file_name(&raw))
        .or_else(|| ArchivePath::sanitize_file_name(&fallback_name))
        .unwrap_or_else(|| "file".to_owned());
    let inner_path = ArchivePath::parse(&entry_name)?;

    let mut builder = IndexBuilder::new(
        path.to_path_buf(),
        format,
        fingerprint,
        IndexLimits::default(),
    );
    builder.push(EntryMeta {
        name: entry_name,
        inner_path,
        kind: EntryKind::File,
        size: info.uncompressed_size,
        compressed_size: Some(fingerprint.len),
        modified: info.modified,
        encrypted: false,
        symlink_target: None,
        compression_method: Some(compression_label(format).to_owned()),
    })?;
    Ok(builder.finish())
}

fn read_gzip_header(file: &mut File) -> Result<SingleHeaderInfo, Error> {
    let mut fixed = [0u8; 10];
    file.read_exact(&mut fixed)
        .map_err(|err| Error::InvalidArchive(format!("truncated gzip header: {err}")))?;
    if fixed[0] != 0x1F || fixed[1] != 0x8B || fixed[2] != 8 {
        return Err(Error::InvalidArchive(
            "invalid gzip magic/method".to_owned(),
        ));
    }
    let flags = fixed[3];
    let mtime = u32::from_le_bytes([fixed[4], fixed[5], fixed[6], fixed[7]]);
    let modified = (mtime > 0).then(|| UNIX_EPOCH + Duration::from_secs(u64::from(mtime)));

    if flags & 0x04 != 0 {
        // FEXTRA
        let mut xlen_buf = [0u8; 2];
        file.read_exact(&mut xlen_buf)
            .map_err(|err| Error::InvalidArchive(format!("truncated gzip FEXTRA: {err}")))?;
        let xlen = u16::from_le_bytes(xlen_buf);
        file.seek(SeekFrom::Current(i64::from(xlen)))?;
    }

    let fname = if flags & 0x08 != 0 {
        // FNAME (null-terminated, bounded read)
        read_nul_terminated(file, MAX_GZIP_FNAME_BYTES).map(decode_gzip_fname)
    } else {
        None
    };

    Ok(SingleHeaderInfo {
        fname,
        modified,
        // Never trust gzip trailer ISIZE (mod 2^32) or decompress the full stream.
        uncompressed_size: None,
    })
}

fn read_nul_terminated(file: &mut File, limit: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut byte = [0u8; 1];
    while out.len() < limit {
        let n = file.read(&mut byte).ok()?;
        if n == 0 {
            return None;
        }
        if byte[0] == 0 {
            return Some(out);
        }
        out.push(byte[0]);
    }
    None
}

fn decode_gzip_fname(bytes: Vec<u8>) -> String {
    if let Ok(s) = std::str::from_utf8(&bytes) {
        return s.to_owned();
    }
    if let Some(decoded) =
        encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(&bytes)
    {
        return decoded.into_owned();
    }
    let (decoded, _, _) = encoding_rs::WINDOWS_1252.decode(&bytes);
    decoded.into_owned()
}

fn read_bzip2_header(file: &mut File) -> Result<SingleHeaderInfo, Error> {
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic)
        .map_err(|err| Error::InvalidArchive(format!("truncated bzip2 header: {err}")))?;
    if !magic.starts_with(b"BZh") || !matches!(magic[3], b'1'..=b'9') {
        return Err(Error::InvalidArchive("invalid bzip2 magic".to_owned()));
    }
    Ok(SingleHeaderInfo {
        fname: None,
        modified: None,
        uncompressed_size: None,
    })
}

fn read_xz_header_and_footer(file: &mut File, file_len: u64) -> Result<SingleHeaderInfo, Error> {
    let mut header = [0u8; 12];
    file.read_exact(&mut header)
        .map_err(|err| Error::InvalidArchive(format!("truncated xz header: {err}")))?;
    if !header.starts_with(&[0xFD, b'7', b'z', b'X', b'Z', 0x00]) {
        return Err(Error::InvalidArchive("invalid xz magic".to_owned()));
    }
    let uncompressed_size = parse_single_stream_xz_size(file, &header[6..8], file_len);
    Ok(SingleHeaderInfo {
        fname: None,
        modified: None,
        uncompressed_size,
    })
}

/// Attempts an O(1) footer+index read for single-stream XZ files.
fn parse_single_stream_xz_size(file: &mut File, header_flags: &[u8], file_len: u64) -> Option<u64> {
    if file_len < 24 {
        return None;
    }
    file.seek(SeekFrom::End(-12)).ok()?;
    let mut footer = [0u8; 12];
    file.read_exact(&mut footer).ok()?;
    if &footer[10..12] != b"YZ" || &footer[8..10] != header_flags {
        return None;
    }
    let backward_raw = u32::from_le_bytes([footer[4], footer[5], footer[6], footer[7]]);
    let index_size = (u64::from(backward_raw) + 1).checked_mul(4)?;
    if index_size > MAX_XZ_INDEX_BYTES || index_size + 24 > file_len {
        return None;
    }

    let index_offset = file_len.checked_sub(12 + index_size)?;
    file.seek(SeekFrom::Start(index_offset)).ok()?;
    let mut index_buf = vec![0u8; usize::try_from(index_size).ok()?];
    file.read_exact(&mut index_buf).ok()?;
    if index_buf.first() != Some(&0x00) {
        return None;
    }

    let mut pos = 1usize;
    let count = decode_xz_vli(&index_buf, &mut pos)?;
    if count > MAX_XZ_INDEX_RECORDS {
        return None;
    }
    let mut total_uncompressed = 0u64;
    let mut total_blocks_padded = 0u64;
    for _ in 0..count {
        let unpadded = decode_xz_vli(&index_buf, &mut pos)?;
        let uncompressed = decode_xz_vli(&index_buf, &mut pos)?;
        let padded = (unpadded.checked_add(3)?) & !3;
        total_blocks_padded = total_blocks_padded.checked_add(padded)?;
        total_uncompressed = total_uncompressed.checked_add(uncompressed)?;
    }
    // Verify the index covers exactly the single stream starting at offset 0.
    let expected_len = 12u64
        .checked_add(total_blocks_padded)?
        .checked_add(index_size)?
        .checked_add(12)?;
    (expected_len == file_len).then_some(total_uncompressed)
}

fn decode_xz_vli(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..63).step_by(7) {
        let byte = *buf.get(*pos)?;
        *pos += 1;
        value |= u64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn read_zstd_header(file: &mut File) -> Result<SingleHeaderInfo, Error> {
    let mut header = [0u8; 18];
    let n = file.read(&mut header)?;
    if n < 4 || header[..4] != [0x28, 0xB5, 0x2F, 0xFD] {
        return Err(Error::InvalidArchive("invalid zstd magic".to_owned()));
    }
    let uncompressed_size = zstd::zstd_safe::get_frame_content_size(&header[..n])
        .ok()
        .flatten();
    Ok(SingleHeaderInfo {
        fname: None,
        modified: None,
        uncompressed_size,
    })
}

fn compression_label(format: ArchiveFormat) -> &'static str {
    match format {
        ArchiveFormat::SingleGz => "GZip",
        ArchiveFormat::SingleBz2 => "BZip2",
        ArchiveFormat::SingleXz => "XZ",
        ArchiveFormat::SingleZst => "Zstd",
        _ => "Unknown",
    }
}
