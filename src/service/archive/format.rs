//! Archive format taxonomy, compression levels, and detection rules.

use std::{ffi::OsStr, fs::File, io::Read, path::Path};

use super::error::Error;

/// Supported archive and single-file compressed formats for reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArchiveFormat {
    Zip,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    TarZst,
    SevenZ,
    SingleGz,
    SingleBz2,
    SingleXz,
    SingleZst,
}

impl ArchiveFormat {
    /// Returns `true` when this format wraps a single compressed file rather
    /// than a multi-entry container.
    #[must_use]
    pub const fn is_single_file(self) -> bool {
        matches!(
            self,
            Self::SingleGz | Self::SingleBz2 | Self::SingleXz | Self::SingleZst
        )
    }
}

/// Supported archive formats for creating new archives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WriteFormat {
    Zip,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    TarZst,
    SevenZ,
}

impl WriteFormat {
    /// Canonical lowercase file extension (including leading `.`).
    #[must_use]
    pub const fn extension(&self) -> &'static str {
        match self {
            Self::Zip => ".zip",
            Self::Tar => ".tar",
            Self::TarGz => ".tar.gz",
            Self::TarBz2 => ".tar.bz2",
            Self::TarXz => ".tar.xz",
            Self::TarZst => ".tar.zst",
            Self::SevenZ => ".7z",
        }
    }

    /// Returns `true` if this format supports content encryption.
    #[must_use]
    pub const fn supports_encryption(&self) -> bool {
        matches!(self, Self::Zip | Self::SevenZ)
    }

    /// Returns `true` if this format supports encrypting file names/headers.
    #[must_use]
    pub const fn supports_filename_encryption(&self) -> bool {
        matches!(self, Self::SevenZ)
    }
}

/// Coarse compression speed/ratio preset used during archive creation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CompressionLevel {
    Fast,
    #[default]
    Normal,
    Maximum,
}

/// Extensions that are technically ZIP or gzip containers on disk but should
/// not be treated as browsable archives by default.
const EXCLUDED_EXTENSIONS: &[&str] = &[
    ".svgz", ".docx", ".xlsx", ".pptx", ".odt", ".ods", ".odp", ".epub", ".apk", ".jar", ".xpi",
    ".kra",
];

/// Compound extensions matched before single-file compression extensions.
const COMPOUND_EXTENSIONS: &[(&str, ArchiveFormat)] = &[
    (".tar.gz", ArchiveFormat::TarGz),
    (".tar.bz2", ArchiveFormat::TarBz2),
    (".tar.xz", ArchiveFormat::TarXz),
    (".tar.zst", ArchiveFormat::TarZst),
];

/// Simple extensions checked after excluded and compound extensions.
const SIMPLE_EXTENSIONS: &[(&str, ArchiveFormat)] = &[
    (".tgz", ArchiveFormat::TarGz),
    (".tbz2", ArchiveFormat::TarBz2),
    (".tbz", ArchiveFormat::TarBz2),
    (".txz", ArchiveFormat::TarXz),
    (".tzst", ArchiveFormat::TarZst),
    (".zip", ArchiveFormat::Zip),
    (".tar", ArchiveFormat::Tar),
    (".7z", ArchiveFormat::SevenZ),
    (".gz", ArchiveFormat::SingleGz),
    (".bz2", ArchiveFormat::SingleBz2),
    (".xz", ArchiveFormat::SingleXz),
    (".zst", ArchiveFormat::SingleZst),
];

const SUPPORTED_MIMES: &[&str] = &[
    "application/zip",
    "application/x-zip",
    "application/x-zip-compressed",
    "application/x-tar",
    "application/x-compressed-tar",
    "application/x-gzip",
    "application/gzip",
    "application/x-bzip",
    "application/x-bzip2",
    "application/x-bzip-compressed-tar",
    "application/x-bzip2-compressed-tar",
    "application/x-xz",
    "application/x-xz-compressed-tar",
    "application/zstd",
    "application/x-zstd",
    "application/x-zstd-compressed-tar",
    "application/x-7z-compressed",
];

/// Detects an archive format solely from a file name.
///
/// Matches compound `.tar.*` extensions before single-file `.gz`/`.bz2`/`.xz`/`.zst`
/// extensions and excludes `.svgz` and office/package ZIP containers.
#[must_use]
pub fn detect_format_from_name(name: &OsStr) -> Option<ArchiveFormat> {
    let lower = name.to_string_lossy().to_ascii_lowercase();
    if EXCLUDED_EXTENSIONS.iter().any(|ext| lower.ends_with(ext)) {
        return None;
    }
    for &(ext, fmt) in COMPOUND_EXTENSIONS {
        if lower.ends_with(ext) {
            return Some(fmt);
        }
    }
    for &(ext, fmt) in SIMPLE_EXTENSIONS {
        if lower.ends_with(ext) {
            return Some(fmt);
        }
    }
    None
}

/// Detects an archive format from a file path, using name precedence first and
/// falling back to magic-byte sniffing for non-excluded files.
///
/// # Errors
/// Returns [`Error::Io`] if sniffing magic bytes fails to open or read `path`.
pub fn detect_format(path: &Path) -> Result<Option<ArchiveFormat>, Error> {
    let Some(name) = path.file_name() else {
        return Ok(None);
    };
    let lower = name.to_string_lossy().to_ascii_lowercase();
    if EXCLUDED_EXTENSIONS.iter().any(|ext| lower.ends_with(ext)) {
        return Ok(None);
    }
    if let Some(fmt) = detect_format_from_name(name) {
        return Ok(Some(fmt));
    }

    let mut file = File::open(path)?;
    let mut header = [0u8; 265];
    let n = file.read(&mut header)?;
    Ok(sniff_magic(&header[..n]))
}

/// Returns `true` if `mime` corresponds to a supported archive or compressed
/// format (explicitly excluding `image/svg+xml-compressed` and office/package
/// containers).
#[must_use]
pub fn is_supported_archive_mime(mime: &str) -> bool {
    let normalized = mime
        .split(';')
        .next()
        .unwrap_or(mime)
        .trim()
        .to_ascii_lowercase();
    if normalized == "image/svg+xml-compressed" {
        return false;
    }
    SUPPORTED_MIMES.contains(&normalized.as_str())
}

/// Strips a single-file compression extension from `name` to derive a fallback
/// inner entry name (for example `server.log.gz` -> `server.log`).
#[must_use]
pub fn strip_single_compression_ext(name: &OsStr, format: ArchiveFormat) -> String {
    let raw = name.to_string_lossy();
    let lower = raw.to_ascii_lowercase();
    let ext = match format {
        ArchiveFormat::SingleGz => ".gz",
        ArchiveFormat::SingleBz2 => ".bz2",
        ArchiveFormat::SingleXz => ".xz",
        ArchiveFormat::SingleZst => ".zst",
        _ => return raw.into_owned(),
    };
    let stripped = if lower.ends_with(ext) {
        &raw[..raw.len() - ext.len()]
    } else {
        raw.as_ref()
    };
    if stripped.is_empty() {
        "file".to_owned()
    } else {
        stripped.to_owned()
    }
}

fn sniff_magic(buf: &[u8]) -> Option<ArchiveFormat> {
    if buf.len() >= 4
        && (buf.starts_with(b"PK\x03\x04")
            || buf.starts_with(b"PK\x05\x06")
            || buf.starts_with(b"PK\x07\x08"))
    {
        return Some(ArchiveFormat::Zip);
    }
    if buf.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        return Some(ArchiveFormat::SevenZ);
    }
    if buf.len() >= 262 && &buf[257..262] == b"ustar" {
        return Some(ArchiveFormat::Tar);
    }
    if buf.starts_with(&[0x1F, 0x8B]) {
        return Some(ArchiveFormat::SingleGz);
    }
    if buf.len() >= 4 && buf.starts_with(b"BZh") && matches!(buf[3], b'1'..=b'9') {
        return Some(ArchiveFormat::SingleBz2);
    }
    if buf.starts_with(&[0xFD, b'7', b'z', b'X', b'Z', 0x00]) {
        return Some(ArchiveFormat::SingleXz);
    }
    if buf.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
        return Some(ArchiveFormat::SingleZst);
    }
    None
}
