//! Linux `/proc/self/mountinfo` parser and kernel octal escape decoder.
//!
//! Reference: <https://man7.org/linux/man-pages/man5/proc_pid_mountinfo.5.html>.

use std::path::PathBuf;

const MOUNTINFO_ESCAPES: &[(&[u8], u8)] = &[
    (br"\040", b' '),
    (br"\011", b'\t'),
    (br"\012", b'\n'),
    (br"\134", b'\\'),
];

/// One parsed mount entry from Linux `/proc/self/mountinfo`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountEntry {
    /// Decoded mount point path (field 5 in `mountinfo`).
    pub mount_point: PathBuf,
    /// Raw filesystem type bytes (first field after the `-` separator).
    pub fs_type: Vec<u8>,
}

/// Read and parse `/proc/self/mountinfo` on Linux.
///
/// # Errors
/// Reports filesystem I/O errors reading `/proc/self/mountinfo`.
#[cfg(target_os = "linux")]
pub fn read_proc_mountinfo() -> std::io::Result<Vec<MountEntry>> {
    let bytes = std::fs::read("/proc/self/mountinfo")?;
    Ok(parse_mountinfo(&bytes))
}

/// Parse Linux `/proc/self/mountinfo` bytes into mount entries with decoded absolute paths.
#[must_use]
pub fn parse_mountinfo(input: &[u8]) -> Vec<MountEntry> {
    input
        .split(|&byte| byte == b'\n')
        .filter_map(parse_mountinfo_line)
        .collect()
}

fn parse_mountinfo_line(line: &[u8]) -> Option<MountEntry> {
    // Field 5 is the mount path; optional fields end at "-" before the filesystem type.
    let fields: Vec<_> = line.split(|&byte| byte == b' ').collect();
    let separator = fields.iter().position(|field| *field == b"-")?;
    let fs_type = *fields.get(separator + 1)?;
    let raw_mount = *fields.get(4)?;
    let mount_point = decode_mount_path(raw_mount);
    mount_point.is_absolute().then(|| MountEntry {
        mount_point,
        fs_type: fs_type.to_vec(),
    })
}

/// Decode a raw `mountinfo` path field into a [`PathBuf`], preserving arbitrary Unix bytes.
#[must_use]
pub fn decode_mount_path(raw: &[u8]) -> PathBuf {
    let unescaped = unescape_octal(raw);
    #[cfg(unix)]
    {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};
        PathBuf::from(OsString::from_vec(unescaped))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(&unescaped).into_owned())
    }
}

/// Unescape the kernel octal escapes (`\040`, `\011`, `\012`, `\134`) used in `mountinfo`.
#[must_use]
pub fn unescape_octal(mut bytes: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(bytes.len());
    while let Some((&byte, rest)) = bytes.split_first() {
        let escape = MOUNTINFO_ESCAPES
            .iter()
            .find_map(|&(prefix, value)| bytes.strip_prefix(prefix).map(|tail| (tail, value)));
        if let Some((tail, value)) = escape {
            result.push(value);
            bytes = tail;
        } else {
            result.push(byte);
            bytes = rest;
        }
    }
    result
}

#[cfg(test)]
mod tests;
