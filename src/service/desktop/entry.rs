//! FreeDesktop Desktop Entry Specification 1.5 parsing, Dolphin-aligned trust
//! evaluation, and `Exec=` field-code expansion for in-directory `.desktop` launchers.
//!
//! References:
//! - <https://specifications.freedesktop.org/desktop-entry-spec/1.5/>
//! - KDE Frameworks `KDesktopFile::isAuthorizedDesktopFile` (path + POSIX `+x` trust model)

mod exec;
mod locale;
#[cfg(test)]
mod tests;
mod trust;

use std::{
    borrow::Cow,
    ffi::OsString,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use freedesktop_desktop_entry::DesktopEntry;
use sha2::{Digest, Sha256};
use url::Url;

use crate::persistence::regular_file::{self, SymlinkPolicy};

pub(crate) use exec::try_exec_available;
pub use trust::{TrustMutation, TrustReason, TrustStatus, clear_executable, make_executable};

use exec::expand_exec;
#[cfg(test)]
use locale::{LocaleEnv, build_locale_candidates};
pub(crate) use locale::{preferred_locales, sanitize_display_text};
use trust::{evaluate_trust, set_fd_executable, standard_trusted_dirs};

/// Upper bound on bytes read from a `.desktop` file so oversized or non-launcher
/// files cannot stall directory enrichment or launch checks.
pub const MAX_DESKTOP_ENTRY_BYTES: u64 = 64 * 1024;

const RELEVANT_KEYS: &[&str] = &[
    "Type",
    "Name",
    "Comment",
    "Icon",
    "Exec",
    "TryExec",
    "Path",
    "Terminal",
    "URL",
    "Hidden",
    "DBusActivatable",
];

/// Errors produced while inspecting, validating, or launching a `.desktop` entry.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot read desktop entry {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("desktop entry is not a regular file: {0}")]
    NotFile(PathBuf),
    #[error("desktop entry exceeds the {limit}-byte limit: {path}")]
    TooLarge { path: PathBuf, limit: u64 },
    #[error("desktop entry is not valid UTF-8: {0}")]
    InvalidUtf8(PathBuf),
    #[error("invalid desktop entry syntax in {path}: {detail}")]
    Parse { path: PathBuf, detail: String },
    #[error("desktop entry is marked Hidden=true: {0}")]
    Hidden(PathBuf),
    #[error("desktop entry has unsupported or missing Type ({entry_type:?}): {path}")]
    UnsupportedType {
        path: PathBuf,
        entry_type: Option<String>,
    },
    #[error("desktop entry is missing a valid Name: {0}")]
    MissingName(PathBuf),
    #[error("application desktop entry has neither Exec nor DBusActivatable=true: {0}")]
    MissingExec(PathBuf),
    #[error("invalid Exec command in {path}: {detail}")]
    InvalidExec { path: PathBuf, detail: String },
    #[error("link desktop entry is missing a valid URL: {0}")]
    InvalidUrl(PathBuf),
    #[error("required TryExec executable {program:?} was not found for {path}")]
    TryExecNotFound { path: PathBuf, program: String },
    #[error("desktop entry is not trusted for direct execution: {0}")]
    Untrusted(PathBuf),
    #[error("D-Bus activation failed for {bus_name} ({path}): {detail}")]
    DbusActivation {
        path: PathBuf,
        bus_name: String,
        detail: String,
    },
}

/// Supported in-directory Desktop Entry 1.5 kinds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Application(ApplicationEntry),
    Link(LinkEntry),
}

/// How a `Type=Application` desktop entry is launched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchTarget {
    /// Direct process execution via `Exec=`.
    Exec(String),
    /// D-Bus activation via `org.freedesktop.Application`, with an optional `Exec=` fallback.
    Dbus {
        bus_name: String,
        fallback_exec: Option<String>,
    },
}

impl LaunchTarget {
    /// `Exec=` command string when present (directly or as a D-Bus fallback).
    #[must_use]
    pub fn exec(&self) -> Option<&str> {
        match self {
            Self::Exec(exec) => Some(exec.as_str()),
            Self::Dbus { fallback_exec, .. } => fallback_exec.as_deref(),
        }
    }
}

/// Application launcher fields (`Type=Application`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplicationEntry {
    pub launch: LaunchTarget,
    pub try_exec: Option<String>,
    pub working_dir: Option<PathBuf>,
    pub terminal: bool,
}

/// Link shortcut fields (`Type=Link`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkEntry {
    pub url: String,
}

/// Desktop Entry `Icon=` key value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconValue {
    /// Absolute filesystem path per Desktop Entry Spec 1.5 (`Icon=/abs/path/icon.png`).
    Path(PathBuf),
    /// FreeDesktop Icon Theme name (`Icon=firefox`).
    Name(String),
}

/// Cryptographic and filesystem identity captured when a `.desktop` file is read from disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EntryFingerprint {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    len: u64,
    sha256: [u8; 32],
}

impl EntryFingerprint {
    fn from_metadata_and_bytes(metadata: &fs::Metadata, bytes: &[u8]) -> Self {
        let digest = Sha256::digest(bytes);
        let mut sha256 = [0u8; 32];
        sha256.copy_from_slice(&digest);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                device: metadata.dev(),
                inode: metadata.ino(),
                len: metadata.len(),
                sha256,
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                len: metadata.len(),
                sha256,
            }
        }
    }
}

/// Unforgeable proof token authorizing [`super::Desktop::launch_desktop_entry`] to
/// execute a reviewed and verified `.desktop` entry.
///
/// Producible only through [`DesktopEntryFile::authorize_trusted`] (when the entry is
/// already trusted) or [`DesktopEntryFile::reverify_approved`] (after verifying the
/// on-disk file identity and SHA-256 content digest still match the reviewed entry).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorizedDesktopEntry {
    entry: DesktopEntryFile,
    marked_executable: bool,
}

impl AuthorizedDesktopEntry {
    /// The verified desktop entry authorized for execution.
    #[must_use]
    pub fn entry(&self) -> &DesktopEntryFile {
        &self.entry
    }

    /// Whether approval added the POSIX execute bit (`+x`) on the verified descriptor.
    #[must_use]
    pub const fn marked_executable(&self) -> bool {
        self.marked_executable
    }

    /// Consume this proof token and yield the underlying entry metadata.
    #[must_use]
    pub fn into_entry(self) -> DesktopEntryFile {
        self.entry
    }
}

/// Result of reverifying a user-approved `.desktop` entry against disk before launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalOutcome {
    /// On-disk file identity and SHA-256 content still match the reviewed entry.
    Authorized(AuthorizedDesktopEntry),
    /// The file or symlink target changed while approval was pending; re-prompt with this fresh parse.
    Changed(Box<DesktopEntryFile>),
}

/// Parsed and validated FreeDesktop `.desktop` launcher file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopEntryFile {
    path: PathBuf,
    resolved_path: PathBuf,
    name: String,
    comment: Option<String>,
    icon: Option<IconValue>,
    trust: TrustStatus,
    kind: EntryKind,
    fingerprint: Option<EntryFingerprint>,
}

impl DesktopEntryFile {
    /// Original path passed when reading this `.desktop` file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Canonicalized filesystem path resolved when reading this `.desktop` file.
    #[must_use]
    pub fn resolved_path(&self) -> &Path {
        &self.resolved_path
    }

    /// Localized display `Name` from `[Desktop Entry]`.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Optional localized `Comment` from `[Desktop Entry]`.
    #[must_use]
    pub fn comment(&self) -> Option<&str> {
        self.comment.as_deref()
    }

    /// Optional parsed `Icon=` value.
    #[must_use]
    pub fn icon(&self) -> Option<&IconValue> {
        self.icon.as_ref()
    }

    /// Trust state evaluated when this entry was read from disk.
    #[must_use]
    pub const fn trust(&self) -> TrustStatus {
        self.trust
    }

    /// Parsed launcher kind (`Application` or `Link`).
    #[must_use]
    pub fn kind(&self) -> &EntryKind {
        &self.kind
    }

    /// Filesystem and SHA-256 content identity captured when loaded from disk (`None` for string parses).
    #[cfg(test)]
    #[must_use]
    const fn fingerprint(&self) -> Option<EntryFingerprint> {
        self.fingerprint
    }

    /// Read, parse, and evaluate trust for a `.desktop` file on disk using the
    /// active process locale environment (with an optional highest-priority
    /// application locale such as `"zh_CN"` or `"en-US"`).
    ///
    /// # Errors
    /// Reports I/O, size-limit, UTF-8, syntax, `Hidden=true`, or required-field errors.
    pub fn from_path(path: &Path, preferred_locale: Option<&str>) -> Result<Self, Error> {
        let locales = preferred_locales(preferred_locale);
        let trusted_dirs = standard_trusted_dirs();
        Self::from_path_with_context(path, &locales, &trusted_dirs)
    }

    /// Read, parse, and evaluate trust with explicit locale preferences and
    /// standard trusted directories (used directly in unit tests).
    ///
    /// # Errors
    /// Reports I/O, size-limit, UTF-8, syntax, `Hidden=true`, or required-field errors.
    pub(super) fn from_path_with_context(
        path: &Path,
        locales: &[String],
        trusted_dirs: &[PathBuf],
    ) -> Result<Self, Error> {
        let read = regular_file::read_to_string_bounded(
            path,
            MAX_DESKTOP_ENTRY_BYTES,
            SymlinkPolicy::Follow,
        )
        .map_err(|source| map_regular_file_read_error(path, source))?;
        let resolved_path = fs::canonicalize(path).map_err(|source| Error::Io {
            path: path.to_owned(),
            source,
        })?;
        let fingerprint =
            EntryFingerprint::from_metadata_and_bytes(&read.metadata, read.contents.as_bytes());
        let trust = evaluate_trust(path, &resolved_path, &read.metadata, trusted_dirs);
        Self::parse_str_with_fingerprint(
            path,
            &resolved_path,
            &read.contents,
            locales,
            trust,
            Some(fingerprint),
        )
    }

    /// Issue an execution proof token directly when this entry is already trusted
    /// and backed by an on-disk fingerprint.
    ///
    /// # Errors
    /// Returns `Err(self)` when the entry is untrusted or lacks an on-disk fingerprint
    /// and therefore requires explicit verification.
    pub fn authorize_trusted(self) -> Result<AuthorizedDesktopEntry, Self> {
        if self.trust.is_trusted() && self.fingerprint.is_some() {
            Ok(AuthorizedDesktopEntry {
                entry: self,
                marked_executable: false,
            })
        } else {
            Err(self)
        }
    }

    /// Re-open `&self.path` once without blocking, verify its `(dev, ino)` and SHA-256
    /// digest still match the reviewed entry, optionally apply `fchmod +x` directly to
    /// that verified descriptor, and mint an [`AuthorizedDesktopEntry`] proof token.
    ///
    /// If the target file or symlink changed while the confirmation prompt was open,
    /// no permission mutation occurs and [`ApprovalOutcome::Changed`] returns a fresh
    /// parse from that same descriptor so the caller can re-prompt the user.
    ///
    /// # Errors
    /// Reports I/O, non-regular-file, size-limit, UTF-8, or parse failures on the current target.
    pub fn reverify_approved(
        &self,
        trust: TrustMutation,
        preferred_locale: Option<&str>,
    ) -> Result<ApprovalOutcome, Error> {
        let locales = preferred_locales(preferred_locale);
        let trusted_dirs = standard_trusted_dirs();
        self.reverify_approved_with_context(trust, &locales, &trusted_dirs)
    }

    /// Reverify user approval against explicit locale preferences and trusted directories.
    ///
    /// # Errors
    /// Reports I/O, non-regular-file, size-limit, UTF-8, or parse failures on the current target.
    pub(super) fn reverify_approved_with_context(
        &self,
        trust: TrustMutation,
        locales: &[String],
        trusted_dirs: &[PathBuf],
    ) -> Result<ApprovalOutcome, Error> {
        let mut opened = regular_file::open(&self.path, SymlinkPolicy::Follow)
            .map_err(|source| map_regular_file_open_error(&self.path, source))?;
        if opened.metadata.len() > MAX_DESKTOP_ENTRY_BYTES {
            return Err(Error::TooLarge {
                path: self.path.clone(),
                limit: MAX_DESKTOP_ENTRY_BYTES,
            });
        }
        let capacity =
            usize::try_from(opened.metadata.len().min(MAX_DESKTOP_ENTRY_BYTES)).unwrap_or(0);
        let mut bytes = Vec::with_capacity(capacity);
        opened
            .file
            .by_ref()
            .take(MAX_DESKTOP_ENTRY_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|source| Error::Io {
                path: self.path.clone(),
                source,
            })?;
        if bytes.len() as u64 > MAX_DESKTOP_ENTRY_BYTES {
            return Err(Error::TooLarge {
                path: self.path.clone(),
                limit: MAX_DESKTOP_ENTRY_BYTES,
            });
        }

        let current_fp = EntryFingerprint::from_metadata_and_bytes(&opened.metadata, &bytes);
        if self.fingerprint == Some(current_fp) {
            let mut authorized_entry = self.clone();
            let mut marked_executable = false;
            if trust == TrustMutation::MarkExecutable && !authorized_entry.trust.is_trusted() {
                match set_fd_executable(&opened.file, &opened.metadata, true) {
                    Ok(changed) => {
                        marked_executable = changed;
                        if changed && let Ok(updated_meta) = opened.file.metadata() {
                            authorized_entry.trust = evaluate_trust(
                                &authorized_entry.path,
                                &authorized_entry.resolved_path,
                                &updated_meta,
                                trusted_dirs,
                            );
                        }
                    }
                    Err(error) => {
                        tracing::warn!(
                            path = %authorized_entry.resolved_path.display(),
                            %error,
                            "could not add +x bit to verified desktop entry; launching once"
                        );
                    }
                }
            }
            return Ok(ApprovalOutcome::Authorized(AuthorizedDesktopEntry {
                entry: authorized_entry,
                marked_executable,
            }));
        }

        let text = String::from_utf8(bytes).map_err(|_| Error::InvalidUtf8(self.path.clone()))?;
        let resolved_path = fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        let fresh_trust =
            evaluate_trust(&self.path, &resolved_path, &opened.metadata, trusted_dirs);
        let fresh = Self::parse_str_with_fingerprint(
            &self.path,
            &resolved_path,
            &text,
            locales,
            fresh_trust,
            Some(current_fp),
        )?;
        Ok(ApprovalOutcome::Changed(Box::new(fresh)))
    }

    /// Parse a `.desktop` document string into a validated [`DesktopEntryFile`] for unit tests.
    ///
    /// # Errors
    /// Reports syntax, `Hidden=true`, unsupported `Type=`, or missing required-field errors.
    #[cfg(test)]
    fn parse_str(
        path: &Path,
        resolved_path: &Path,
        content: &str,
        locales: &[String],
        trust: TrustStatus,
    ) -> Result<Self, Error> {
        Self::parse_str_with_fingerprint(path, resolved_path, content, locales, trust, None)
    }

    fn parse_str_with_fingerprint(
        path: &Path,
        resolved_path: &Path,
        content: &str,
        locales: &[String],
        trust: TrustStatus,
        fingerprint: Option<EntryFingerprint>,
    ) -> Result<Self, Error> {
        let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
        let parse_path = safe_parse_path(resolved_path);
        let parsed =
            decode_entry(parse_path.as_ref(), content, locales).map_err(|detail| Error::Parse {
                path: path.to_owned(),
                detail,
            })?;

        if parsed.hidden() {
            return Err(Error::Hidden(path.to_owned()));
        }

        let name = parsed
            .name(locales)
            .map(|value| sanitize_display_text(&value))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| Error::MissingName(path.to_owned()))?;

        let comment = parsed
            .comment(locales)
            .map(|value| sanitize_display_text(&value))
            .filter(|value| !value.is_empty());

        let icon = parsed
            .icon()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| {
                let candidate = Path::new(value);
                if candidate.is_absolute() {
                    IconValue::Path(candidate.to_path_buf())
                } else {
                    IconValue::Name(value.to_owned())
                }
            });

        let kind = match parsed.type_().map(str::trim) {
            Some("Application") => {
                let exec = parsed
                    .exec()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned);
                let dbus_name = parsed
                    .dbus_activatable()
                    .then(|| derive_dbus_name(path).or_else(|| derive_dbus_name(resolved_path)))
                    .flatten();
                let launch = match (dbus_name, exec) {
                    (Some(bus_name), fallback_exec) => LaunchTarget::Dbus {
                        bus_name,
                        fallback_exec,
                    },
                    (None, Some(exec)) => LaunchTarget::Exec(exec),
                    (None, None) => return Err(Error::MissingExec(path.to_owned())),
                };
                let try_exec = parsed
                    .try_exec()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned);
                let working_dir = parsed
                    .path()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from);
                EntryKind::Application(ApplicationEntry {
                    launch,
                    try_exec,
                    working_dir,
                    terminal: parsed.terminal(),
                })
            }
            Some("Link") => {
                let raw_url = parsed
                    .url()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| Error::InvalidUrl(path.to_owned()))?;
                if raw_url.chars().any(char::is_control) || Url::parse(raw_url).is_err() {
                    return Err(Error::InvalidUrl(path.to_owned()));
                }
                EntryKind::Link(LinkEntry {
                    url: raw_url.to_owned(),
                })
            }
            other => {
                return Err(Error::UnsupportedType {
                    path: path.to_owned(),
                    entry_type: other.map(str::to_owned),
                });
            }
        };

        Ok(Self {
            path: path.to_owned(),
            resolved_path: resolved_path.to_owned(),
            name,
            comment,
            icon,
            trust,
            kind,
            fingerprint,
        })
    }

    /// Human-readable command or target URL summary for confirmation dialogs and Properties.
    #[must_use]
    pub fn target_preview(&self) -> String {
        match &self.kind {
            EntryKind::Application(app) => match &app.launch {
                LaunchTarget::Exec(exec)
                | LaunchTarget::Dbus {
                    fallback_exec: Some(exec),
                    ..
                } => sanitize_display_text(exec),
                LaunchTarget::Dbus {
                    bus_name,
                    fallback_exec: None,
                } => format!("dbus://{bus_name}"),
            },
            EntryKind::Link(link) => sanitize_display_text(&link.url),
        }
    }

    /// Expand `Exec=` into an `argv` vector per Desktop Entry Specification 1.5.
    ///
    /// # Errors
    /// Returns [`Error::MissingExec`] or [`Error::InvalidExec`] when `Exec=` is
    /// absent, empty, has unmatched quotes, or yields no executable token.
    pub fn expand_exec_args(&self, targets: &[&str]) -> Result<Vec<OsString>, Error> {
        let EntryKind::Application(app) = &self.kind else {
            return Err(Error::MissingExec(self.path.clone()));
        };
        let Some(exec) = app.launch.exec() else {
            return Err(Error::MissingExec(self.path.clone()));
        };
        let icon = self.icon.as_ref().map(|icon| match icon {
            IconValue::Path(path) => path.to_string_lossy().into_owned(),
            IconValue::Name(name) => name.clone(),
        });
        expand_exec(exec, icon.as_deref(), &self.name, &self.path, targets).map_err(|detail| {
            Error::InvalidExec {
                path: self.path.clone(),
                detail,
            }
        })
    }
}

/// Returns `true` when `path` ends with a `.desktop` filename extension (ASCII case-insensitive).
#[must_use]
pub fn is_desktop_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("desktop"))
}

fn map_regular_file_open_error(path: &Path, source: io::Error) -> Error {
    match source.kind() {
        io::ErrorKind::IsADirectory | io::ErrorKind::InvalidInput => {
            Error::NotFile(path.to_owned())
        }
        _ => Error::Io {
            path: path.to_owned(),
            source,
        },
    }
}

fn map_regular_file_read_error(path: &Path, source: io::Error) -> Error {
    match source.kind() {
        io::ErrorKind::IsADirectory | io::ErrorKind::InvalidInput => {
            Error::NotFile(path.to_owned())
        }
        io::ErrorKind::InvalidData => {
            if source
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<std::string::FromUtf8Error>())
                .is_some()
            {
                Error::InvalidUtf8(path.to_owned())
            } else {
                Error::TooLarge {
                    path: path.to_owned(),
                    limit: MAX_DESKTOP_ENTRY_BYTES,
                }
            }
        }
        _ => Error::Io {
            path: path.to_owned(),
            source,
        },
    }
}

fn safe_parse_path(path: &Path) -> Cow<'_, Path> {
    let valid_stem = path.as_os_str().as_encoded_bytes().ends_with(b".desktop")
        && path.file_stem().and_then(|stem| stem.to_str()).is_some();
    if valid_stem {
        Cow::Borrowed(path)
    } else {
        Cow::Owned(PathBuf::from("entry.desktop"))
    }
}

fn decode_entry(
    parse_path: &Path,
    content: &str,
    locales: &[String],
) -> Result<DesktopEntry, String> {
    match DesktopEntry::from_str(parse_path, content, Some(locales)) {
        Ok(entry) => Ok(entry),
        Err(initial_error) => {
            // `freedesktop-desktop-entry` rejects `\;` string-list escapes in keys we
            // do not consume (such as `Keywords=`). Retry on just the `[Desktop Entry]`
            // lines for the keys relevant to directory launchers before failing.
            let Some(filtered) = filter_relevant_desktop_entry_section(content) else {
                return Err(initial_error.to_string());
            };
            DesktopEntry::from_str(parse_path, &filtered, Some(locales))
                .map_err(|_| initial_error.to_string())
        }
    }
}

fn filter_relevant_desktop_entry_section(content: &str) -> Option<String> {
    let mut in_desktop_entry = false;
    let mut saw_group = false;
    let mut out = String::new();

    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('[')
            && let Some(group) = rest.strip_suffix(']')
        {
            if group == "Desktop Entry" {
                in_desktop_entry = true;
                saw_group = true;
                out.push_str("[Desktop Entry]\n");
            } else if in_desktop_entry {
                break;
            }
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((raw_key, _)) = raw_line.split_once('=') else {
            continue;
        };
        let key_trimmed = raw_key.trim();
        let base_key = key_trimmed
            .split_once('[')
            .map_or(key_trimmed, |(base, _)| base);
        if RELEVANT_KEYS.contains(&base_key) {
            out.push_str(raw_line);
            out.push('\n');
        }
    }

    saw_group.then_some(out)
}

fn derive_dbus_name(path: &Path) -> Option<String> {
    let file_name = path.file_name()?.to_str()?;
    let stem = file_name.strip_suffix(".desktop")?;
    is_valid_dbus_well_known_name(stem).then(|| stem.to_owned())
}

fn is_valid_dbus_well_known_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 255 || !name.contains('.') {
        return false;
    }
    name.split('.').all(|segment| {
        !segment.is_empty()
            && !segment.as_bytes()[0].is_ascii_digit()
            && segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}
