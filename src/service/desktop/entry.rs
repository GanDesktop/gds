//! FreeDesktop Desktop Entry Specification 1.5 parsing, Dolphin-aligned trust
//! evaluation, and `Exec=` field-code expansion for in-directory `.desktop` launchers.
//!
//! References:
//! - <https://specifications.freedesktop.org/desktop-entry-spec/1.5/>
//! - KDE Frameworks `KDesktopFile::isAuthorizedDesktopFile` (path + POSIX `+x` trust model)

use std::{
    borrow::Cow,
    collections::HashSet,
    env,
    ffi::OsString,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use freedesktop_desktop_entry::DesktopEntry;
use sha2::{Digest, Sha256};
use url::Url;

use crate::persistence::regular_file::{self, SymlinkPolicy};

/// Upper bound on bytes read from a `.desktop` file so oversized or non-launcher
/// files cannot stall directory enrichment or launch checks.
pub const MAX_DESKTOP_ENTRY_BYTES: u64 = 64 * 1024;

const DEFAULT_XDG_DATA_DIRS: [&str; 2] = ["/usr/local/share", "/usr/share"];
const DEFAULT_XDG_CONFIG_DIRS: [&str; 1] = ["/etc/xdg"];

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

/// Why a `.desktop` file is trusted under the Dolphin / `KDesktopFile` rule set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustReason {
    /// Resides under a standard XDG `applications` or `autostart` directory.
    StandardLocation,
    /// Regular file outside standard directories with POSIX execute permission (`+x`).
    ExecutableBit,
}

/// Trust state of a `.desktop` file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustStatus {
    Trusted(TrustReason),
    Untrusted,
}

impl TrustStatus {
    #[must_use]
    pub const fn is_trusted(self) -> bool {
        matches!(self, Self::Trusted(_))
    }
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

/// Permission mutation requested when a user confirms launching an untrusted desktop entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustMutation {
    /// Launch once without modifying file permissions.
    None,
    /// Add the POSIX owner execute bit (`+x`) directly via `fchmod` on the verified
    /// open descriptor before launching, matching Dolphin/KIO's Continue action.
    MarkExecutable,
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

/// Add the POSIX owner execute bit (`0o100`) on a verified open regular-file
/// descriptor so an untrusted `.desktop` file becomes trusted on subsequent launches
/// (matching Dolphin / KIO `makeServiceFileExecutable`).
///
/// # Errors
/// Reports open, regular-file validation, or `fchmod` failures (for example on read-only filesystems).
pub fn make_executable(path: &Path) -> io::Result<()> {
    set_path_executable(path, true)
}

/// Clear POSIX execute permission bits (`0o111`) on a verified open regular-file
/// descriptor to revoke executable trust outside standard XDG application directories.
///
/// # Errors
/// Reports open, regular-file validation, or `fchmod` failures.
pub fn clear_executable(path: &Path) -> io::Result<()> {
    set_path_executable(path, false)
}

fn set_path_executable(path: &Path, executable: bool) -> io::Result<()> {
    let opened = regular_file::open(path, SymlinkPolicy::Follow)?;
    let _ = set_fd_executable(&opened.file, &opened.metadata, executable)?;
    Ok(())
}

fn set_fd_executable(
    file: &fs::File,
    metadata: &fs::Metadata,
    executable: bool,
) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mode = metadata.permissions().mode();
        let next_mode = if executable {
            mode | 0o100
        } else {
            mode & !0o111
        };
        if next_mode == mode {
            return Ok(false);
        }
        let bits = (next_mode & 0o7777) as nix::libc::mode_t;
        nix::sys::stat::fchmod(file, nix::sys::stat::Mode::from_bits_truncate(bits))
            .map_err(io::Error::from)?;
        Ok(true)
    }
    #[cfg(not(unix))]
    {
        let _ = (file, metadata, executable);
        Ok(false)
    }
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

/// Check whether a `TryExec=` executable exists and is executable on this system.
#[must_use]
pub(super) fn try_exec_available(program: &str) -> bool {
    let candidate = Path::new(program);
    if candidate.is_absolute() || program.contains(std::path::MAIN_SEPARATOR) {
        return is_executable_file(candidate);
    }
    let Some(path_env) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path_env)
        .map(|dir| dir.join(program))
        .any(|path| is_executable_file(&path))
}

/// Convert a D-Bus well-known application bus name into its standard
/// `org.freedesktop.Application` object path per Desktop Entry Spec 1.5.
#[must_use]
pub(super) fn dbus_object_path_for_bus_name(bus_name: &str) -> String {
    let mut path = String::with_capacity(bus_name.len() + 1);
    path.push('/');
    for ch in bus_name.chars() {
        match ch {
            '.' => path.push('/'),
            '-' => path.push('_'),
            other => path.push(other),
        }
    }
    path
}

#[derive(Default)]
struct LocaleEnv<'a> {
    preferred: Option<&'a str>,
    language: Option<&'a str>,
    lc_all: Option<&'a str>,
    lc_messages: Option<&'a str>,
    lang: Option<&'a str>,
}

/// Build the FreeDesktop Desktop Entry 1.5 locale preference chain from an
/// optional highest-priority app locale followed by POSIX environment variables
/// (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`).
#[must_use]
fn preferred_locales(preferred: Option<&str>) -> Vec<String> {
    let language = env::var("LANGUAGE").ok();
    let lc_all = env::var("LC_ALL").ok();
    let lc_messages = env::var("LC_MESSAGES").ok();
    let lang = env::var("LANG").ok();
    build_locale_candidates(LocaleEnv {
        preferred,
        language: language.as_deref(),
        lc_all: lc_all.as_deref(),
        lc_messages: lc_messages.as_deref(),
        lang: lang.as_deref(),
    })
}

fn build_locale_candidates(env: LocaleEnv<'_>) -> Vec<String> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();

    if let Some(app_locale) = env.preferred {
        push_locale_variants(app_locale, &mut result, &mut seen);
    }

    let primary_posix = env
        .lc_all
        .filter(|v| !v.is_empty())
        .or_else(|| env.lc_messages.filter(|v| !v.is_empty()))
        .or_else(|| env.lang.filter(|v| !v.is_empty()));
    let is_c_locale = primary_posix.is_some_and(|v| matches!(v, "C" | "POSIX"));

    if !is_c_locale && let Some(languages) = env.language.filter(|v| !v.is_empty()) {
        for item in languages.split(':') {
            push_locale_variants(item, &mut result, &mut seen);
        }
    }

    if let Some(primary) = primary_posix
        && !is_c_locale
    {
        push_locale_variants(primary, &mut result, &mut seen);
    }

    result
}

fn push_locale_variants(raw: &str, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() || matches!(trimmed, "C" | "POSIX") {
        return;
    }
    // Accept BCP-47 tags like `zh-CN` as well as POSIX `zh_CN.UTF-8@modifier`.
    let (base_with_enc, modifier) = match trimmed.split_once('@') {
        Some((before, m)) if !m.is_empty() => (before, Some(m)),
        _ => (trimmed, None),
    };
    let base = base_with_enc
        .split_once('.')
        .map_or(base_with_enc, |(before, _)| before)
        .replace('-', "_");
    if base.is_empty() {
        return;
    }
    let (lang, country) = match base.split_once('_') {
        Some((l, c)) if !l.is_empty() && !c.is_empty() => (l, Some(c)),
        _ => (base.as_str(), None),
    };

    // Spec 1.5 order: lang_COUNTRY@MODIFIER, lang_COUNTRY, lang@MODIFIER, lang
    let mut variants = Vec::with_capacity(4);
    if let (Some(c), Some(m)) = (country, modifier) {
        variants.push(format!("{lang}_{c}@{m}"));
    }
    if let Some(c) = country {
        variants.push(format!("{lang}_{c}"));
    }
    if let Some(m) = modifier {
        variants.push(format!("{lang}@{m}"));
    }
    variants.push(lang.to_owned());

    for variant in variants {
        if seen.insert(variant.clone()) {
            out.push(variant);
        }
    }
}

/// Evaluate `.desktop` trust aligned with KDE/Dolphin (`KDesktopFile::isAuthorizedDesktopFile`):
///
/// 1. Trusted if located inside a standard XDG `applications` or `autostart`
///    directory (checking both the entry's canonical parent directory and its
///    canonical target so symlinked system entries on NixOS/Flatpak stay trusted).
/// 2. Otherwise trusted if it is a regular file with POSIX execute permission
///    bits (`+x`) and not world-writable (`0o002 == 0`).
fn evaluate_trust(
    original_path: &Path,
    resolved_path: &Path,
    metadata: &fs::Metadata,
    trusted_dirs: &[PathBuf],
) -> TrustStatus {
    if is_in_trusted_dirs(original_path, resolved_path, trusted_dirs) {
        return TrustStatus::Trusted(TrustReason::StandardLocation);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mode = metadata.permissions().mode();
        if metadata.is_file() && (mode & 0o111 != 0) && (mode & 0o002 == 0) {
            return TrustStatus::Trusted(TrustReason::ExecutableBit);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
    }
    TrustStatus::Untrusted
}

fn is_in_trusted_dirs(
    original_path: &Path,
    resolved_path: &Path,
    trusted_dirs: &[PathBuf],
) -> bool {
    let original_parent = original_path
        .parent()
        .and_then(|parent| fs::canonicalize(parent).ok());
    let resolved_parent = resolved_path.parent();

    for dir in trusted_dirs {
        let dir_canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.clone());
        if resolved_path.starts_with(dir)
            || resolved_path.starts_with(&dir_canonical)
            || resolved_parent.is_some_and(|p| p.starts_with(dir) || p.starts_with(&dir_canonical))
        {
            return true;
        }
        if let Some(orig_parent) = original_parent.as_deref()
            && (orig_parent.starts_with(dir) || orig_parent.starts_with(&dir_canonical))
        {
            return true;
        }
    }
    false
}

/// Standard XDG `applications` and `autostart` directories per XDG Base Directory
/// Specification (ignoring relative environment values).
#[must_use]
fn standard_trusted_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let data_home = env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| directories::BaseDirs::new().map(|base| base.data_dir().to_path_buf()));
    if let Some(home) = data_home {
        dirs.push(home.join("applications"));
    }

    let data_dirs: Vec<PathBuf> = env::var_os("XDG_DATA_DIRS")
        .filter(|v| !v.is_empty())
        .map(|raw| env::split_paths(&raw).filter(|p| p.is_absolute()).collect())
        .filter(|list: &Vec<PathBuf>| !list.is_empty())
        .unwrap_or_else(|| {
            DEFAULT_XDG_DATA_DIRS
                .into_iter()
                .map(PathBuf::from)
                .collect()
        });
    for dir in data_dirs {
        let app_dir = dir.join("applications");
        if !dirs.contains(&app_dir) {
            dirs.push(app_dir);
        }
    }

    let config_home = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| directories::BaseDirs::new().map(|base| base.config_dir().to_path_buf()));
    if let Some(home) = config_home {
        dirs.push(home.join("autostart"));
    }

    let config_dirs: Vec<PathBuf> = env::var_os("XDG_CONFIG_DIRS")
        .filter(|v| !v.is_empty())
        .map(|raw| env::split_paths(&raw).filter(|p| p.is_absolute()).collect())
        .filter(|list: &Vec<PathBuf>| !list.is_empty())
        .unwrap_or_else(|| {
            DEFAULT_XDG_CONFIG_DIRS
                .into_iter()
                .map(PathBuf::from)
                .collect()
        });
    for dir in config_dirs {
        let autostart = dir.join("autostart");
        if !dirs.contains(&autostart) {
            dirs.push(autostart);
        }
    }

    dirs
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

fn sanitize_display_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        if is_bidi_override(ch) {
            continue;
        }
        if matches!(ch, '\n' | '\r' | '\t') {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        if ch.is_control() {
            continue;
        }
        prev_space = ch == ' ';
        out.push(ch);
    }
    out.trim().to_owned()
}

fn is_bidi_override(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
    )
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

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Split and expand a Desktop Entry `Exec=` value (already unescaped for
/// general Desktop Entry string escapes by `freedesktop-desktop-entry`) per
/// Desktop Entry Spec 1.5.
fn expand_exec(
    exec: &str,
    icon: Option<&str>,
    localized_name: &str,
    desktop_path: &Path,
    targets: &[&str],
) -> Result<Vec<OsString>, String> {
    let tokens = split_exec_tokens(exec)?;
    let mut argv: Vec<OsString> = Vec::new();

    for token in tokens {
        // Per Desktop Entry Spec 1.5, field codes must not be used inside quoted arguments.
        if token.quoted {
            argv.push(OsString::from(token.value));
            continue;
        }
        match token.value.as_str() {
            "%f" | "%u" => {
                if let Some(first) = targets.first() {
                    argv.push(OsString::from(first));
                }
            }
            "%F" | "%U" => {
                for target in targets {
                    argv.push(OsString::from(target));
                }
            }
            "%i" => {
                if let Some(icon_value) = icon.filter(|v| !v.is_empty()) {
                    argv.push(OsString::from("--icon"));
                    argv.push(OsString::from(icon_value));
                }
            }
            "%c" => {
                argv.push(OsString::from(localized_name));
            }
            "%k" => {
                argv.push(desktop_path.as_os_str().to_owned());
            }
            "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {
                // Deprecated field codes are silently ignored per specification.
            }
            other if other.contains('%') => {
                if let Some(expanded) = expand_inline_field_codes(
                    other,
                    localized_name,
                    desktop_path,
                    targets.first().copied(),
                ) {
                    argv.push(expanded);
                }
            }
            other => {
                argv.push(OsString::from(other));
            }
        }
    }

    if argv.is_empty() {
        return Err("Exec command expanded to no executable".to_owned());
    }
    if argv[0].is_empty() {
        return Err("Exec executable name is empty".to_owned());
    }
    Ok(argv)
}

fn expand_inline_field_codes(
    token: &str,
    localized_name: &str,
    desktop_path: &Path,
    first_target: Option<&str>,
) -> Option<OsString> {
    let mut out = OsString::with_capacity(token.len());
    let mut chars = token.chars();
    let mut dropped_for_missing_target = false;

    while let Some(ch) = chars.next() {
        if ch != '%' {
            let mut buf = [0u8; 4];
            out.push(ch.encode_utf8(&mut buf));
            continue;
        }
        match chars.next() {
            Some('%') => out.push("%"),
            Some('c') => out.push(localized_name),
            Some('k') => out.push(desktop_path.as_os_str()),
            Some('f' | 'u') => {
                if let Some(target) = first_target {
                    out.push(target);
                } else {
                    dropped_for_missing_target = true;
                }
            }
            Some('d' | 'D' | 'n' | 'N' | 'v' | 'm' | 'F' | 'U' | 'i') => {
                // Deprecated or standalone-only codes ignored inline.
            }
            Some(_) | None => {
                // Unknown field codes are ignored per Desktop Entry Spec 1.5.
            }
        }
    }

    if dropped_for_missing_target && out.is_empty() {
        None
    } else {
        Some(out)
    }
}

struct ExecToken {
    value: String,
    quoted: bool,
}

fn split_exec_tokens(exec: &str) -> Result<Vec<ExecToken>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quoted = false;
    let mut chars = exec.chars();

    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                in_token = true;
                quoted = true;
                loop {
                    match chars
                        .next()
                        .ok_or_else(|| "unterminated double quote".to_owned())?
                    {
                        '"' => break,
                        '\\' => match chars
                            .next()
                            .ok_or_else(|| "unterminated escape in double quotes".to_owned())?
                        {
                            escaped @ ('"' | '`' | '$' | '\\') => current.push(escaped),
                            other => {
                                current.push('\\');
                                current.push(other);
                            }
                        },
                        other => current.push(other),
                    }
                }
            }
            '\\' => {
                in_token = true;
                current.push(chars.next().unwrap_or('\\'));
            }
            c if c.is_ascii_whitespace() => {
                if in_token {
                    tokens.push(ExecToken {
                        value: std::mem::take(&mut current),
                        quoted,
                    });
                    in_token = false;
                    quoted = false;
                }
            }
            other => {
                in_token = true;
                current.push(other);
            }
        }
    }

    if in_token {
        tokens.push(ExecToken {
            value: current,
            quoted,
        });
    }

    Ok(tokens)
}

#[cfg(test)]
mod tests;
