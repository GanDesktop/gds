//! IEEE CRC-32 helper and image-engine error mapping for `.svgz` decompression.

#[cfg(test)]
use super::Error;

/// Computes the IEEE 802.3 CRC-32 checksum over `bytes`.
pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    crc32fast::hash(bytes)
}

#[cfg(test)]
pub(crate) fn decompress_svgz_bounded(data: &[u8], max_bytes: usize) -> Result<Vec<u8>, Error> {
    crate::service::svg::decompress_svgz_bounded(data, max_bytes).map_err(Error::from_svg_error)
}

#[cfg(test)]
mod tests;
