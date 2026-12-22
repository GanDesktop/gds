//! Filesystem safety guards for extraction: Zip Slip, symlinks, `O_NOFOLLOW`, and limits.

use std::{
    collections::{HashSet, VecDeque},
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Component, Path, PathBuf},
};

use tokio_util::sync::CancellationToken;

use crate::service::archive::{address::ArchivePath, error::Error, read::check_cancelled};

const COPY_BUF_BYTES: usize = 64 * 1024;
const PROGRESS_EMIT_INTERVAL_BYTES: u64 = 256 * 1024;
const MAX_SYMLINK_TARGET_BYTES: usize = 4096;
const MAX_SYMLINK_HOPS: usize = 40;
const MAX_RENAME_ATTEMPTS: usize = 10_000;
const COMPOUND_ARCHIVE_EXTS: &[&str] = &[".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"];

pub(super) struct CopyLimits {
    pub max_total_bytes: Option<u64>,
    pub max_compression_ratio: Option<u64>,
    pub ratio_check_min_bytes: u64,
    pub archive_file_size: u64,
}

#[cfg(unix)]
pub(crate) fn available_disk_space(path: &Path) -> Option<u64> {
    let stat = nix::sys::statvfs::statvfs(path).ok()?;
    #[allow(clippy::useless_conversion)]
    let blocks = u64::try_from(stat.blocks_available()).ok()?;
    #[allow(clippy::useless_conversion)]
    let frag = u64::try_from(stat.fragment_size()).ok()?;
    Some(blocks.saturating_mul(frag))
}

#[cfg(not(unix))]
pub(crate) fn available_disk_space(_path: &Path) -> Option<u64> {
    None
}

pub(crate) fn check_disk_space(required: Option<u64>, available: Option<u64>) -> Result<(), Error> {
    if let (Some(required), Some(available)) = (required, available)
        && required > available
    {
        return Err(Error::InsufficientSpace {
            required,
            available,
        });
    }
    Ok(())
}

pub(super) fn write_single_stream(
    reader: &mut dyn Read,
    dest_file: &Path,
    max_bytes: u64,
    cancel: &CancellationToken,
) -> Result<u64, Error> {
    let mut out = create_file_no_follow(dest_file, true)?;
    let mut written = 0u64;
    let limits = CopyLimits {
        max_total_bytes: Some(max_bytes),
        max_compression_ratio: None,
        ratio_check_min_bytes: 0,
        archive_file_size: 1,
    };
    copy_with_limits(reader, &mut out, &limits, &mut written, cancel, None)?;
    out.flush()?;
    Ok(written)
}

pub(super) fn copy_with_limits(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    limits: &CopyLimits,
    total_written: &mut u64,
    cancel: &CancellationToken,
    mut on_progress: Option<&mut dyn FnMut(u64)>,
) -> Result<(), Error> {
    let mut buf = [0u8; COPY_BUF_BYTES];
    let archive_size = limits.archive_file_size.max(1);
    let mut last_emitted = *total_written;
    loop {
        check_cancelled(cancel)?;
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        let next = total_written
            .checked_add(n as u64)
            .ok_or_else(|| Error::LimitExceeded("extracted byte count overflow".to_owned()))?;
        if let Some(limit) = limits.max_total_bytes
            && next > limit
        {
            return Err(Error::LimitExceeded(format!(
                "extraction exceeds {limit} bytes"
            )));
        }
        if let Some(max_ratio) = limits.max_compression_ratio
            && next >= limits.ratio_check_min_bytes
            && next / archive_size > max_ratio
        {
            return Err(Error::LimitExceeded(format!(
                "extraction ratio exceeds {max_ratio}x"
            )));
        }
        writer.write_all(&buf[..n])?;
        *total_written = next;
        if let Some(cb) = on_progress.as_deref_mut()
            && next.saturating_sub(last_emitted) >= PROGRESS_EMIT_INTERVAL_BYTES
        {
            last_emitted = next;
            cb(next);
        }
    }
}

pub(super) fn matches_filter(entry: &ArchivePath, filter: &HashSet<ArchivePath>) -> bool {
    if filter.contains(entry) {
        return true;
    }
    filter
        .iter()
        .any(|selected| entry.is_descendant_of(selected))
}

pub(super) fn join_safe_relative(dest_dir: &Path, rel: &ArchivePath) -> Result<PathBuf, Error> {
    let mut out = dest_dir.to_path_buf();
    for seg in rel.segments() {
        let mut comps = Path::new(seg).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(_)), None) => out.push(seg),
            _ => return Err(Error::PathTraversal(rel.to_string())),
        }
    }
    Ok(out)
}

pub(super) fn ensure_real_dir_chain(dest_dir: &Path, target_dir: &Path) -> Result<(), Error> {
    let rel = target_dir
        .strip_prefix(dest_dir)
        .map_err(|_| Error::PathTraversal(target_dir.display().to_string()))?;
    let mut cursor = dest_dir.to_path_buf();
    for comp in rel.components() {
        let Component::Normal(name) = comp else {
            return Err(Error::PathTraversal(target_dir.display().to_string()));
        };
        cursor.push(name);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(Error::PathTraversal(format!(
                    "refusing to traverse symlink directory: {}",
                    cursor.display()
                )));
            }
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                return Err(Error::AlreadyExists(cursor));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&cursor)?;
            }
            Err(err) => return Err(Error::Io(err)),
        }
    }
    Ok(())
}

fn is_unsafe_absolute_target(raw: &str, normalized: &str) -> bool {
    normalized.starts_with('/')
        || Path::new(raw).is_absolute()
        || (normalized.len() >= 2
            && normalized.as_bytes()[0].is_ascii_alphabetic()
            && normalized.as_bytes()[1] == b':')
}

fn prepend_target_segments(pending: &mut VecDeque<OsString>, raw: &str) -> Result<(), Error> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(Error::PathTraversal(format!(
            "invalid symlink target: {raw}"
        )));
    }
    let normalized = raw.replace('\\', "/");
    if is_unsafe_absolute_target(raw, &normalized) {
        return Err(Error::PathTraversal(format!(
            "refusing absolute symlink target: {raw}"
        )));
    }
    for seg in normalized.split('/').rev() {
        if !seg.is_empty() && seg != "." {
            pending.push_front(OsString::from(seg));
        }
    }
    Ok(())
}

fn validate_existing_parent_chain(dest_dir: &Path, rel_parent: &Path) -> Result<(), Error> {
    let mut cursor = dest_dir.to_path_buf();
    let mut deepest_existing = dest_dir.to_path_buf();
    for comp in rel_parent.components() {
        let Component::Normal(name) = comp else {
            return Err(Error::PathTraversal(rel_parent.display().to_string()));
        };
        cursor.push(name);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(Error::PathTraversal(format!(
                    "refusing to traverse symlink directory: {}",
                    cursor.display()
                )));
            }
            Ok(meta) if meta.is_dir() => {
                deepest_existing.clone_from(&cursor);
            }
            Ok(_) => return Err(Error::AlreadyExists(cursor)),
            Err(err) if err.kind() == ErrorKind::NotFound => break,
            Err(err) => return Err(Error::Io(err)),
        }
    }
    let canon_dest = fs::canonicalize(dest_dir)?;
    let canon_parent = fs::canonicalize(&deepest_existing)?;
    if !canon_parent.starts_with(&canon_dest) {
        return Err(Error::PathTraversal(format!(
            "symlink parent escapes destination root: {}",
            deepest_existing.display()
        )));
    }
    Ok(())
}

/// Validates that creating a symlink at `entry_path` pointing to `link_target`
/// cannot escape `dest_dir`, including through chained existing/extracted
/// symlinks or reverse-ordered parent (`..`) traversal.
///
/// Returns the relative paths (from `dest_dir`) popped by `..` during
/// resolution so the caller can reject later symlinks placed at those paths.
pub(super) fn validate_safe_symlink(
    dest_dir: &Path,
    entry_path: &Path,
    link_target: &str,
    traversed_by_dotdot: &HashSet<PathBuf>,
) -> Result<Vec<PathBuf>, Error> {
    let rel_entry = entry_path
        .strip_prefix(dest_dir)
        .map_err(|_| Error::PathTraversal(entry_path.display().to_string()))?;
    if traversed_by_dotdot.contains(rel_entry) {
        return Err(Error::PathTraversal(format!(
            "refusing symlink at path traversed by parent reference: {}",
            rel_entry.display()
        )));
    }

    let parent = entry_path.parent().unwrap_or(dest_dir);
    let rel_parent = parent
        .strip_prefix(dest_dir)
        .map_err(|_| Error::PathTraversal(entry_path.display().to_string()))?;
    validate_existing_parent_chain(dest_dir, rel_parent)?;

    let mut pending = VecDeque::new();
    prepend_target_segments(&mut pending, link_target)?;

    let mut cursor: Vec<OsString> = rel_parent
        .components()
        .filter_map(|c| match c {
            Component::Normal(name) => Some(name.to_os_string()),
            _ => None,
        })
        .collect();
    let mut popped_by_dotdot = Vec::new();
    let mut hops = 0usize;

    while let Some(seg) = pending.pop_front() {
        if seg == OsStr::new("..") {
            if cursor.is_empty() {
                return Err(Error::PathTraversal(format!(
                    "symlink escapes destination root: {link_target}"
                )));
            }
            let popped_rel: PathBuf = cursor.iter().collect();
            cursor.pop();
            popped_by_dotdot.push(popped_rel);
            continue;
        }
        cursor.push(seg);
        let candidate = cursor
            .iter()
            .fold(dest_dir.to_path_buf(), |acc, part| acc.join(part));
        match fs::symlink_metadata(&candidate) {
            Ok(meta) if meta.file_type().is_symlink() => {
                hops += 1;
                if hops > MAX_SYMLINK_HOPS {
                    return Err(Error::PathTraversal(format!(
                        "symlink target exceeds maximum indirection depth: {link_target}"
                    )));
                }
                cursor.pop();
                let nested = fs::read_link(&candidate)?;
                let nested_str = nested.to_str().ok_or_else(|| {
                    Error::PathTraversal(
                        "refusing non-UTF-8 intermediate symlink target".to_owned(),
                    )
                })?;
                prepend_target_segments(&mut pending, nested_str)?;
            }
            Ok(_) => {}
            Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(err) => return Err(Error::Io(err)),
        }
    }
    Ok(popped_by_dotdot)
}

pub(super) fn read_symlink_target(reader: &mut dyn Read) -> Result<String, Error> {
    let mut buf = Vec::new();
    let mut limited = reader.take((MAX_SYMLINK_TARGET_BYTES + 1) as u64);
    limited.read_to_end(&mut buf)?;
    if buf.len() > MAX_SYMLINK_TARGET_BYTES {
        return Err(Error::LimitExceeded(
            "symlink target exceeds maximum length".to_owned(),
        ));
    }
    String::from_utf8(buf)
        .map_err(|_| Error::InvalidArchive("symlink target is not valid UTF-8".to_owned()))
}

fn split_stem_and_ext(path: &Path) -> (String, String) {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return (String::new(), String::new());
    };
    let lower = name.to_ascii_lowercase();
    for ext in COMPOUND_ARCHIVE_EXTS {
        if lower.ends_with(ext) && name.len() > ext.len() {
            let split_at = name.len() - ext.len();
            if let (Some(stem), Some(suffix)) = (name.get(..split_at), name.get(split_at..)) {
                return (stem.to_owned(), suffix.to_owned());
            }
        }
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (stem, ext)
}

pub(super) fn next_available_name(path: &Path) -> Result<PathBuf, Error> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let (stem, ext) = split_stem_and_ext(path);
    for idx in 1..=MAX_RENAME_ATTEMPTS {
        let candidate = parent.join(format!("{stem} ({idx}){ext}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return Ok(candidate);
        }
    }
    Err(Error::AlreadyExists(path.to_path_buf()))
}

#[cfg(unix)]
pub(super) fn create_file_no_follow(path: &Path, overwrite: bool) -> Result<File, Error> {
    use nix::fcntl::{OFlag, open};
    use nix::sys::stat::Mode;

    let mut flags = OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_NOFOLLOW;
    flags |= if overwrite {
        OFlag::O_TRUNC
    } else {
        OFlag::O_EXCL
    };
    let fd = open(path, flags, Mode::from_bits_truncate(0o644)).map_err(|errno| {
        if errno == nix::errno::Errno::ELOOP {
            Error::PathTraversal(format!(
                "refusing to write through symlink: {}",
                path.display()
            ))
        } else {
            Error::Io(std::io::Error::from_raw_os_error(errno as i32))
        }
    })?;
    Ok(File::from(fd))
}

#[cfg(not(unix))]
pub(super) fn create_file_no_follow(path: &Path, overwrite: bool) -> Result<File, Error> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(Error::PathTraversal(format!(
            "refusing to write through symlink: {}",
            path.display()
        )));
    }
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true);
    if overwrite {
        opts.truncate(true);
    } else {
        opts.create_new(true);
    }
    Ok(opts.open(path)?)
}

#[cfg(unix)]
pub(super) fn apply_unix_mode(path: &Path, mode: Option<u32>) {
    use std::os::unix::fs::PermissionsExt as _;
    let Some(raw) = mode else {
        return;
    };
    // Strip setuid/setgid/sticky bits for extraction safety.
    let safe_bits = raw & 0o777;
    if safe_bits != 0 {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(safe_bits));
    }
}

#[cfg(not(unix))]
pub(super) fn apply_unix_mode(_path: &Path, _mode: Option<u32>) {}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn copy_with_limits_emits_throttled_mid_file_progress() {
        let data = vec![1u8; 1024 * 1024];
        let mut reader = Cursor::new(data);
        let mut writer = Vec::new();
        let mut written = 0u64;
        let mut updates = Vec::new();
        let limits = CopyLimits {
            max_total_bytes: None,
            max_compression_ratio: None,
            ratio_check_min_bytes: 0,
            archive_file_size: 1,
        };
        let mut on_progress = |bytes: u64| updates.push(bytes);
        copy_with_limits(
            &mut reader,
            &mut writer,
            &limits,
            &mut written,
            &CancellationToken::new(),
            Some(&mut on_progress),
        )
        .unwrap();
        assert_eq!(written, 1024 * 1024);
        assert_eq!(
            updates,
            vec![256 * 1024, 512 * 1024, 768 * 1024, 1024 * 1024]
        );
    }
}
