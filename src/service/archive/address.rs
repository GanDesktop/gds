//! Normalized inner archive paths and lossless `archive://` URI addresses.

use std::{
    fmt,
    path::{Path, PathBuf},
    str::FromStr,
};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode, percent_encode};

use super::error::Error;

/// URI scheme prefix used by canonical archive addresses.
pub const ARCHIVE_URI_SCHEME: &str = "archive://";

/// Encodes all bytes except RFC 3986 unreserved characters and `/`.
///
/// Encoding bytes >= 0x80 guarantees valid ASCII output and lossless round-trips
/// for CJK UTF-8 names and arbitrary non-UTF-8 Unix path bytes, while encoding
/// `!`, `?`, `#`, `%`, and spaces unambiguously.
const ARCHIVE_PATH_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// Validated, normalized relative `/`-separated UTF-8 path inside an archive.
///
/// The empty string represents the archive root. Values never contain leading
/// or trailing `/`, `.` or `..` segments, backslashes, or NUL bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ArchivePath(String);

impl ArchivePath {
    /// Returns the archive root path (empty string).
    #[must_use]
    pub fn root() -> Self {
        Self(String::new())
    }

    /// Parses a strict relative inner path from external or URI input.
    ///
    /// Converts `\` to `/`, rejects NUL bytes, leading `/`, Windows drive
    /// prefixes, empty interior segments, `.`, and `..`.
    ///
    /// # Errors
    /// Returns [`Error::InvalidAddress`] or [`Error::PathTraversal`] when the
    /// input violates path invariants.
    pub fn parse(raw: &str) -> Result<Self, Error> {
        if raw.is_empty() {
            return Ok(Self::root());
        }
        let normalized = raw.replace('\\', "/");
        if normalized.contains('\0') {
            return Err(Error::PathTraversal(raw.to_owned()));
        }
        if normalized.starts_with('/') || has_windows_drive_prefix(&normalized) {
            return Err(Error::PathTraversal(raw.to_owned()));
        }
        let trimmed = normalized.trim_end_matches('/');
        if trimmed.is_empty() {
            return Err(Error::InvalidAddress(raw.to_owned()));
        }
        let mut segments = Vec::new();
        for seg in trimmed.split('/') {
            if seg.is_empty() || seg == "." {
                return Err(Error::InvalidAddress(raw.to_owned()));
            }
            if seg == ".." {
                return Err(Error::PathTraversal(raw.to_owned()));
            }
            segments.push(seg);
        }
        Ok(Self(segments.join("/")))
    }

    /// Sanitizes an entry path read from an archive header.
    ///
    /// Converts `\` to `/`, collapses redundant `/` and `.` segments (such as
    /// `./dir/file` in tarballs), and trims trailing `/`. Strictly rejects NUL
    /// bytes, absolute paths, Windows drive prefixes, and `..` segments.
    ///
    /// # Errors
    /// Returns [`Error::PathTraversal`] if the entry attempts to escape the
    /// archive root.
    pub fn sanitize_entry(raw: &str) -> Result<Self, Error> {
        if raw.contains('\0') {
            return Err(Error::PathTraversal(raw.to_owned()));
        }
        let normalized = raw.replace('\\', "/");
        if normalized.starts_with('/') || has_windows_drive_prefix(&normalized) {
            return Err(Error::PathTraversal(raw.to_owned()));
        }
        let mut segments = Vec::new();
        for seg in normalized.split('/') {
            if seg.is_empty() || seg == "." {
                continue;
            }
            if seg == ".." {
                return Err(Error::PathTraversal(raw.to_owned()));
            }
            segments.push(seg);
        }
        Ok(Self(segments.join("/")))
    }

    /// Sanitizes a single basename (for example from a gzip `FNAME` header).
    ///
    /// Drops any directory prefix, rejects `.`, `..`, empty strings, and NUL
    /// bytes.
    #[must_use]
    pub fn sanitize_file_name(raw: &str) -> Option<String> {
        let leaf = raw
            .split(['/', '\\'])
            .next_back()
            .unwrap_or(raw)
            .trim_matches('\0');
        let cleaned: String = leaf.chars().filter(|ch| !ch.is_control()).collect();
        if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
            return None;
        }
        Some(cleaned)
    }

    /// Returns `true` when this path is the archive root.
    #[must_use]
    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns the normalized `/`-separated path string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Iterates over path segments (empty for the archive root).
    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/').filter(|s| !s.is_empty())
    }

    /// Returns the number of path segments (0 for the archive root).
    #[must_use]
    pub fn depth(&self) -> usize {
        self.segments().count()
    }

    /// Returns the leaf name, or `None` at the archive root.
    #[must_use]
    pub fn file_name(&self) -> Option<&str> {
        if self.is_root() {
            None
        } else {
            self.0
                .rsplit_once('/')
                .map_or(Some(self.0.as_str()), |(_, leaf)| Some(leaf))
        }
    }

    /// Returns the parent path, or `None` at the archive root.
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        if self.is_root() {
            return None;
        }
        match self.0.rsplit_once('/') {
            Some((dir, _)) => Some(Self(dir.to_owned())),
            None => Some(Self::root()),
        }
    }

    /// Appends a single validated child segment.
    ///
    /// # Errors
    /// Returns [`Error::InvalidAddress`] or [`Error::PathTraversal`] if `name`
    /// is empty, contains separators or NUL bytes, or is `.` / `..`.
    pub fn child(&self, name: &str) -> Result<Self, Error> {
        if name.is_empty()
            || name == "."
            || name.contains('/')
            || name.contains('\\')
            || name.contains('\0')
        {
            return Err(Error::InvalidAddress(name.to_owned()));
        }
        if name == ".." {
            return Err(Error::PathTraversal(name.to_owned()));
        }
        if self.is_root() {
            Ok(Self(name.to_owned()))
        } else {
            Ok(Self(format!("{}/{name}", self.0)))
        }
    }

    /// Returns `true` if `self` lies strictly beneath `prefix`.
    #[must_use]
    pub fn is_descendant_of(&self, prefix: &Self) -> bool {
        if prefix.is_root() {
            return !self.is_root();
        }
        self.0
            .strip_prefix(&prefix.0)
            .is_some_and(|rest| rest.starts_with('/'))
    }

    /// Returns the relative path of `self` after stripping `prefix`.
    #[must_use]
    pub fn strip_prefix(&self, prefix: &Self) -> Option<Self> {
        if prefix.is_root() {
            return Some(self.clone());
        }
        if self == prefix {
            return Some(Self::root());
        }
        self.0
            .strip_prefix(&prefix.0)
            .and_then(|rest| rest.strip_prefix('/'))
            .map(|rest| Self(rest.to_owned()))
    }
}

impl fmt::Display for ArchivePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for ArchivePath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for ArchivePath {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

/// Complete location of an archive root or an inner entry within an archive.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ArchiveAddress {
    /// Local filesystem path to the archive file itself.
    pub archive_path: PathBuf,
    /// Normalized inner entry path (empty at archive root).
    pub inner: ArchivePath,
}

impl ArchiveAddress {
    /// Constructs an address pointing at the archive root.
    #[must_use]
    pub fn root(path: impl Into<PathBuf>) -> Self {
        Self {
            archive_path: path.into(),
            inner: ArchivePath::root(),
        }
    }

    /// Constructs an address pointing at `inner` inside `path`.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>, inner: ArchivePath) -> Self {
        Self {
            archive_path: path.into(),
            inner,
        }
    }

    /// Returns the local archive file path.
    #[must_use]
    pub fn archive_path(&self) -> &Path {
        &self.archive_path
    }

    /// Returns the inner archive path.
    #[must_use]
    pub fn inner(&self) -> &ArchivePath {
        &self.inner
    }

    /// Returns `true` when this address points at the archive root.
    #[must_use]
    pub fn is_root(&self) -> bool {
        self.inner.is_root()
    }

    /// Returns the parent directory inside the archive, or `None` at the root.
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        self.inner.parent().map(|parent| Self {
            archive_path: self.archive_path.clone(),
            inner: parent,
        })
    }

    /// Returns a child address within the current directory.
    ///
    /// # Errors
    /// Returns [`Error::InvalidAddress`] or [`Error::PathTraversal`] if `name`
    /// is not a valid single path segment.
    pub fn child(&self, name: &str) -> Result<Self, Error> {
        Ok(Self {
            archive_path: self.archive_path.clone(),
            inner: self.inner.child(name)?,
        })
    }

    /// Returns the leaf entry name, or the archive file name at the root.
    #[must_use]
    pub fn name(&self) -> String {
        if let Some(leaf) = self.inner.file_name() {
            return leaf.to_owned();
        }
        self.archive_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.archive_path.to_string_lossy().into_owned())
    }

    /// Encodes this address as a canonical `archive://` URI.
    ///
    /// Format:
    /// - Root: `archive://<percent-encoded-archive-path>`
    /// - Entry: `archive://<percent-encoded-archive-path>!<percent-encoded-inner-path>`
    #[must_use]
    pub fn uri(&self) -> String {
        let encoded_archive = encode_path_bytes(path_to_bytes(&self.archive_path));
        if self.inner.is_root() {
            format!("{ARCHIVE_URI_SCHEME}{encoded_archive}")
        } else {
            let encoded_inner =
                percent_encode(self.inner.as_str().as_bytes(), ARCHIVE_PATH_ENCODE_SET);
            format!("{ARCHIVE_URI_SCHEME}{encoded_archive}!{encoded_inner}")
        }
    }

    /// Parses a canonical `archive://` URI back into an [`ArchiveAddress`].
    ///
    /// # Errors
    /// Returns [`Error::InvalidAddress`] or [`Error::PathTraversal`] if the URI
    /// lacks the `archive://` scheme, has an empty archive path, or carries an
    /// invalid inner path.
    pub fn parse(input: &str) -> Result<Self, Error> {
        let Some(rest) = input.strip_prefix(ARCHIVE_URI_SCHEME) else {
            return Err(Error::InvalidAddress(format!(
                "missing {ARCHIVE_URI_SCHEME} scheme: {input}"
            )));
        };
        let (raw_archive, raw_inner) = match rest.split_once('!') {
            Some((archive, inner)) => (archive, Some(inner)),
            None => (rest, None),
        };
        if raw_archive.is_empty() {
            return Err(Error::InvalidAddress(
                "archive path in URI must not be empty".to_owned(),
            ));
        }
        let archive_bytes = decode_percent_bytes(raw_archive)?;
        if archive_bytes.contains(&0) {
            return Err(Error::PathTraversal(input.to_owned()));
        }
        let archive_path = bytes_to_path(archive_bytes)?;

        let inner = match raw_inner {
            None | Some("") => ArchivePath::root(),
            Some(encoded_inner) => {
                let inner_bytes = decode_percent_bytes(encoded_inner)?;
                let inner_str = String::from_utf8(inner_bytes).map_err(|_| {
                    Error::InvalidAddress("inner archive path is not valid UTF-8".to_owned())
                })?;
                ArchivePath::parse(&inner_str)?
            }
        };

        Ok(Self {
            archive_path,
            inner,
        })
    }

    /// Returns a human-readable display string for UI breadcrumbs and errors.
    #[must_use]
    pub fn display_address(&self) -> String {
        if self.inner.is_root() {
            self.archive_path.display().to_string()
        } else {
            format!("{}!/{}", self.archive_path.display(), self.inner)
        }
    }
}

impl fmt::Display for ArchiveAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.uri())
    }
}

impl FromStr for ArchiveAddress {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

fn has_windows_drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn encode_path_bytes(bytes: &[u8]) -> String {
    percent_encode(bytes, ARCHIVE_PATH_ENCODE_SET).to_string()
}

fn decode_percent_bytes(encoded: &str) -> Result<Vec<u8>, Error> {
    if !is_valid_percent_encoding(encoded.as_bytes()) {
        return Err(Error::InvalidAddress(format!(
            "malformed percent-encoding: {encoded}"
        )));
    }
    Ok(percent_decode(encoded.as_bytes()).collect())
}

fn is_valid_percent_encoding(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    true
}

#[cfg(unix)]
fn path_to_bytes(path: &Path) -> &[u8] {
    use std::os::unix::ffi::OsStrExt as _;
    path.as_os_str().as_bytes()
}

#[cfg(not(unix))]
fn path_to_bytes(path: &Path) -> &[u8] {
    path.to_str().map_or(&[], str::as_bytes)
}

#[cfg(unix)]
fn bytes_to_path(bytes: Vec<u8>) -> Result<PathBuf, Error> {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};
    Ok(PathBuf::from(OsString::from_vec(bytes)))
}

#[cfg(not(unix))]
fn bytes_to_path(bytes: Vec<u8>) -> Result<PathBuf, Error> {
    let s = String::from_utf8(bytes)
        .map_err(|_| Error::InvalidAddress("archive path is not valid UTF-8".to_owned()))?;
    Ok(PathBuf::from(s))
}
