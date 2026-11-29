//! Bounded gzip/DEFLATE decompression (`.svgz`) and IEEE CRC-32 helpers.
//!
//! `usvg` delegates `.svgz` decompression to an unbounded in-memory gunzip call; pre-decompressing
//! with [`decompress_svgz_bounded`] caps the decoded XML size so malicious compressed SVGs fail
//! deterministically with [`Error::TooLarge`] instead of exhausting host memory.

use std::io::Read;

use flate2::bufread::MultiGzDecoder;

use super::Error;

/// Computes the IEEE 802.3 CRC-32 checksum over `bytes`.
pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    crc32fast::hash(bytes)
}

/// Returns `true` when `bytes` begins with the RFC 1952 gzip magic header (`1F 8B`).
pub(crate) fn is_gzip_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1F, 0x8B])
}

/// Decompresses a gzip-wrapped `.svgz` byte stream, enforcing a strict output cap of `max_bytes`.
///
/// # Errors
/// Returns [`Error::TooLarge`] when the uncompressed XML exceeds `max_bytes`, or an SVG parse error
/// when the gzip container or DEFLATE stream is malformed.
pub(crate) fn decompress_svgz_bounded(data: &[u8], max_bytes: usize) -> Result<Vec<u8>, Error> {
    if !is_gzip_magic(data) {
        return Err(malformed_gzip());
    }
    let limit = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut output = Vec::new();
    let mut reader = MultiGzDecoder::new(data).take(limit);
    reader
        .read_to_end(&mut output)
        .map_err(|_| malformed_gzip())?;

    if output.len() > max_bytes {
        return Err(Error::TooLarge {
            limit_bytes: max_bytes as u64,
            actual_bytes: output.len() as u64,
        });
    }
    Ok(output)
}

fn malformed_gzip() -> Error {
    Error::Svg(resvg::usvg::Error::MalformedGZip)
}

#[cfg(test)]
mod tests;
