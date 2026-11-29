//! MS-OXRTFCP section 2.3.2, including the seeded 4096-byte sliding dictionary.
use super::mapi::Reader;
use anyhow::{Result, bail, ensure};

const SEED: &[u8; 207] = b"{\\rtf1\\ansi\\mac\\deff0\\deftab720{\\fonttbl;}{\\f0\\fnil \\froman \\fswiss \\fmodern \\fscript \\fdecor MS Sans SerifSymbolArialTimes New RomanCourier{\\colortbl\\red0\\green0\\blue0\r\n\\par \\pard\\plain\\f0\\fs20\\b\\i\\u\\tab\\tx";

fn checksum(bytes: &[u8]) -> u32 {
    let mut crc = 0_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0_u32.wrapping_sub(crc & 1));
        }
    }
    crc
}

pub(super) fn decode(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut input = Reader(bytes);
    let size = input.dword()? as usize;
    ensure!(size == input.0.len(), "bad compressed RTF size");
    let raw_size = input.dword()? as usize;
    ensure!(
        raw_size <= super::super::mime::MAX_DOCUMENT,
        "RTF exceeds limit"
    );
    let format = input.dword()?;
    let crc = input.dword()?;
    if format == 0x414c_454d {
        ensure!(input.0.len() == raw_size, "bad uncompressed RTF size");
        return Ok(input.0.to_vec());
    }
    ensure!(
        format == 0x7546_5a4c && crc == checksum(input.0),
        "bad compressed RTF"
    );
    let mut result = Vec::with_capacity(raw_size);
    let mut dictionary = [0u8; 4096];
    dictionary[..SEED.len()].copy_from_slice(SEED);
    let mut write = SEED.len();
    while !input.0.is_empty() {
        let flags = input.take(1)?[0];
        for bit in 0..8 {
            let (offset, count) = if flags & (1 << bit) == 0 {
                (None, 1)
            } else {
                let reference = u16::from_be_bytes(input.take(2)?.try_into()?);
                let offset = usize::from(reference >> 4);
                if offset == write {
                    ensure!(result.len() == raw_size, "short RTF");
                    return Ok(result);
                }
                (Some(offset), usize::from(reference & 15) + 2)
            };
            ensure!(result.len() + count <= raw_size, "RTF length mismatch");
            for i in 0..count {
                let byte = match offset {
                    Some(start) => dictionary[(start + i) % dictionary.len()],
                    None => input.take(1)?[0],
                };
                dictionary[write] = byte;
                write = (write + 1) % dictionary.len();
                result.push(byte);
            }
        }
    }
    bail!("missing RTF terminator")
}
