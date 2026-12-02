//! Dolphin / `KDesktopFile`-aligned trust evaluation and POSIX execute-bit mutations.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::persistence::regular_file::{self, SymlinkPolicy};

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

/// Permission mutation requested when a user confirms launching an untrusted desktop entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustMutation {
    /// Launch once without modifying file permissions.
    None,
    /// Add the POSIX owner execute bit (`+x`) directly via `fchmod` on the verified
    /// open descriptor before launching, matching Dolphin/KIO's Continue action.
    MarkExecutable,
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

pub(super) fn set_fd_executable(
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

/// Evaluate `.desktop` trust aligned with KDE/Dolphin (`KDesktopFile::isAuthorizedDesktopFile`):
///
/// 1. Trusted if located inside a standard XDG `applications` or `autostart`
///    directory (checking both the entry's canonical parent directory and its
///    canonical target so symlinked system entries on NixOS/Flatpak stay trusted).
/// 2. Otherwise trusted if it is a regular file with POSIX execute permission
///    bits (`+x`) and not world-writable (`0o002 == 0`).
pub(super) fn evaluate_trust(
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
pub(super) fn standard_trusted_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for dir in crate::service::xdg::data_dirs() {
        let app_dir = dir.join("applications");
        if !dirs.contains(&app_dir) {
            dirs.push(app_dir);
        }
    }
    for dir in crate::service::xdg::config_dirs() {
        let autostart = dir.join("autostart");
        if !dirs.contains(&autostart) {
            dirs.push(autostart);
        }
    }
    dirs
}
