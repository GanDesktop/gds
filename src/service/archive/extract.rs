//! Safe, cancellable archive extraction with Zip Slip, symlink, and bomb guards.

mod conflict;
mod formats;
mod safety;

use std::{
    collections::HashSet,
    fmt, fs,
    io::Read,
    path::{Path, PathBuf},
};

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::{
    address::ArchivePath,
    error::Error,
    format::{ArchiveFormat, detect_format},
    read::check_cancelled,
};
use conflict::{
    ConflictCallback, ConflictState, DirChainArgs, DirChainOutcome, IncomingMeta, LeafConflictArgs,
    LeafOutcome, resolve_dir_chain, resolve_leaf_interactive,
};
pub use conflict::{ExtractConflict, ExtractConflictDecision, ExtractConflictKind};
pub(super) use safety::check_disk_space;
use safety::{
    CopyLimits, apply_unix_mode, available_disk_space, copy_with_limits, create_file_no_follow,
    matches_filter, next_available_name, validate_safe_symlink,
};

/// Legacy total extracted byte cap (16 GiB) available for callers opting into an explicit cap.
pub const DEFAULT_MAX_EXTRACT_BYTES: u64 = 16 * 1024 * 1024 * 1024;

/// Default maximum extraction-to-archive ratio guarding against zip bombs.
pub const DEFAULT_MAX_COMPRESSION_RATIO: u64 = 200;

/// Default minimum extracted bytes (128 MiB) before ratio-based bomb detection activates.
pub const DEFAULT_BOMB_RATIO_MIN_BYTES: u64 = 128 * 1024 * 1024;

/// Progress snapshot broadcast during extraction or archive creation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub entries_done: usize,
    pub entries_total: usize,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub current_item: Option<String>,
}

/// Strategy applied when an extraction target already exists on disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConflictPolicy {
    #[default]
    Overwrite,
    Skip,
    Rename,
    Fail,
}

/// Configuration and safety limits for multi-entry archive extraction.
#[derive(Clone)]
pub struct ExtractOptions {
    pub password: Option<String>,
    pub strip_prefix: Option<ArchivePath>,
    pub conflict: ConflictPolicy,
    pub max_total_bytes: Option<u64>,
    pub max_entry_count: Option<usize>,
    pub max_compression_ratio: Option<u64>,
    pub ratio_check_min_bytes: u64,
}

impl fmt::Debug for ExtractOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtractOptions")
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("strip_prefix", &self.strip_prefix)
            .field("conflict", &self.conflict)
            .field("max_total_bytes", &self.max_total_bytes)
            .field("max_entry_count", &self.max_entry_count)
            .field("max_compression_ratio", &self.max_compression_ratio)
            .field("ratio_check_min_bytes", &self.ratio_check_min_bytes)
            .finish()
    }
}

impl Default for ExtractOptions {
    fn default() -> Self {
        Self {
            password: None,
            strip_prefix: None,
            conflict: ConflictPolicy::Overwrite,
            max_total_bytes: None,
            max_entry_count: None,
            max_compression_ratio: Some(DEFAULT_MAX_COMPRESSION_RATIO),
            ratio_check_min_bytes: DEFAULT_BOMB_RATIO_MIN_BYTES,
        }
    }
}

/// Outcome summary returned by [`extract_entries`] and [`extract_all`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtractReport {
    pub extracted: Vec<PathBuf>,
    pub skipped: Vec<ArchivePath>,
    pub cancelled: bool,
}

pub(super) struct ExtractState<'a, 'c> {
    dest_dir: &'a Path,
    pub(super) options: &'a ExtractOptions,
    pub(super) cancel: &'a CancellationToken,
    progress: Option<&'a watch::Sender<Progress>>,
    pub(super) filter: Option<&'a HashSet<ArchivePath>>,
    pub(super) entries_total: usize,
    pub(super) remaining_entries: usize,
    bytes_done: u64,
    pub(super) bytes_total: Option<u64>,
    archive_file_size: u64,
    traversed_by_dotdot: HashSet<PathBuf>,
    conflicts: ConflictState,
    on_conflict: Option<ConflictCallback<'c>>,
    pub(super) report: ExtractReport,
}

impl ExtractState<'_, '_> {
    fn emit_progress(&self, current_item: Option<String>) {
        if let Some(tx) = self.progress {
            tx.send_replace(Progress {
                entries_done: self.report.extracted.len() + self.report.skipped.len(),
                entries_total: self.entries_total,
                bytes_done: self.bytes_done,
                bytes_total: self.bytes_total,
                current_item,
            });
        }
    }

    pub(super) fn check_destination_space(&self) -> Result<(), Error> {
        check_disk_space(self.bytes_total, available_disk_space(self.dest_dir))
    }

    pub(super) fn map_target(
        &self,
        raw_path: &str,
    ) -> Result<Option<(ArchivePath, ArchivePath)>, Error> {
        let inner = ArchivePath::sanitize_entry(raw_path)?;
        if inner.is_root() {
            return Ok(None);
        }
        if let Some(filter) = self.filter
            && !matches_filter(&inner, filter)
        {
            return Ok(None);
        }
        let rel = match &self.options.strip_prefix {
            Some(prefix) => {
                let Some(stripped) = inner.strip_prefix(prefix) else {
                    return Ok(None);
                };
                if stripped.is_root() {
                    return Ok(None);
                }
                stripped
            }
            None => inner.clone(),
        };
        Ok(Some((inner, rel)))
    }

    pub(super) fn is_skipped_entry(&self, rel: &ArchivePath) -> bool {
        self.conflicts.is_skipped(rel)
    }

    pub(super) fn skip_entry(&mut self, inner: ArchivePath) {
        self.report.skipped.push(inner.clone());
        self.emit_progress(Some(inner.as_str().to_owned()));
    }

    fn check_entry_limit(&self) -> Result<(), Error> {
        if let Some(max) = self.options.max_entry_count
            && self.report.extracted.len() >= max
        {
            return Err(Error::LimitExceeded(format!(
                "extraction exceeds {max} entries"
            )));
        }
        Ok(())
    }

    fn write_dir(
        &mut self,
        inner: ArchivePath,
        rel: ArchivePath,
        meta: IncomingMeta,
    ) -> Result<bool, Error> {
        if self.conflicts.is_skipped(&rel) {
            self.skip_entry(inner);
            return Ok(true);
        }
        self.check_entry_limit()?;
        let outcome = resolve_dir_chain(
            &mut self.conflicts,
            self.on_conflict.as_mut(),
            DirChainArgs {
                dest_dir: self.dest_dir,
                strip_prefix: self.options.strip_prefix.as_ref(),
                rel: &rel,
                is_dir_entry: true,
                dir_meta: meta,
                remaining_entries: self.remaining_entries,
            },
        )?;
        match outcome {
            DirChainOutcome::Ready(target) => {
                self.report.extracted.push(target);
                self.emit_progress(Some(inner.as_str().to_owned()));
                Ok(true)
            }
            DirChainOutcome::Skipped => {
                self.skip_entry(inner);
                Ok(true)
            }
            DirChainOutcome::Aborted => {
                self.report.cancelled = true;
                Ok(false)
            }
        }
    }

    fn write_file(
        &mut self,
        inner: ArchivePath,
        rel: ArchivePath,
        meta: IncomingMeta,
        reader: &mut dyn Read,
        unix_mode: Option<u32>,
    ) -> Result<bool, Error> {
        if self.conflicts.is_skipped(&rel) {
            self.skip_entry(inner);
            return Ok(true);
        }
        self.check_entry_limit()?;
        let raw_target = match resolve_dir_chain(
            &mut self.conflicts,
            self.on_conflict.as_mut(),
            DirChainArgs {
                dest_dir: self.dest_dir,
                strip_prefix: self.options.strip_prefix.as_ref(),
                rel: &rel,
                is_dir_entry: false,
                dir_meta: IncomingMeta::default(),
                remaining_entries: self.remaining_entries,
            },
        )? {
            DirChainOutcome::Ready(target) => target,
            DirChainOutcome::Skipped => {
                self.skip_entry(inner);
                return Ok(true);
            }
            DirChainOutcome::Aborted => {
                self.report.cancelled = true;
                return Ok(false);
            }
        };
        let (target, needs_unlink) = match self.resolve_leaf(&inner, raw_target, false, meta)? {
            LeafOutcome::Write {
                target,
                needs_unlink,
            } => (target, needs_unlink),
            LeafOutcome::Skipped => {
                self.skip_entry(inner);
                return Ok(true);
            }
            LeafOutcome::Aborted => {
                self.report.cancelled = true;
                return Ok(false);
            }
        };
        if self.cancel.is_cancelled() {
            self.report.cancelled = true;
            return Ok(false);
        }
        if needs_unlink {
            fs::remove_file(&target)?;
        }
        let mut out = create_file_no_follow(&target, true)?;
        let entries_done = self.report.extracted.len() + self.report.skipped.len();
        let entries_total = self.entries_total;
        let bytes_total = self.bytes_total;
        let progress = self.progress;
        let item_name = inner.as_str();
        let mut emit = |bytes_done: u64| {
            if let Some(tx) = progress {
                tx.send_replace(Progress {
                    entries_done,
                    entries_total,
                    bytes_done,
                    bytes_total,
                    current_item: Some(item_name.to_owned()),
                });
            }
        };
        let limits = CopyLimits {
            max_total_bytes: self.options.max_total_bytes,
            max_compression_ratio: self.options.max_compression_ratio,
            ratio_check_min_bytes: self.options.ratio_check_min_bytes,
            archive_file_size: self.archive_file_size,
        };
        let copy_res = copy_with_limits(
            reader,
            &mut out,
            &limits,
            &mut self.bytes_done,
            self.cancel,
            progress
                .is_some()
                .then_some(&mut emit as &mut dyn FnMut(u64)),
        );
        drop(out);
        match copy_res {
            Ok(()) => {
                apply_unix_mode(&target, unix_mode);
                self.report.extracted.push(target);
                self.emit_progress(Some(inner.as_str().to_owned()));
                Ok(true)
            }
            Err(Error::Cancelled) => {
                let _ = fs::remove_file(&target);
                self.report.cancelled = true;
                Ok(false)
            }
            Err(err) => {
                let _ = fs::remove_file(&target);
                Err(err)
            }
        }
    }

    fn write_symlink(
        &mut self,
        inner: ArchivePath,
        rel: ArchivePath,
        meta: IncomingMeta,
        link_target: &str,
    ) -> Result<bool, Error> {
        if self.conflicts.is_skipped(&rel) {
            self.skip_entry(inner);
            return Ok(true);
        }
        self.check_entry_limit()?;
        let raw_target = match resolve_dir_chain(
            &mut self.conflicts,
            self.on_conflict.as_mut(),
            DirChainArgs {
                dest_dir: self.dest_dir,
                strip_prefix: self.options.strip_prefix.as_ref(),
                rel: &rel,
                is_dir_entry: false,
                dir_meta: IncomingMeta::default(),
                remaining_entries: self.remaining_entries,
            },
        )? {
            DirChainOutcome::Ready(target) => target,
            DirChainOutcome::Skipped => {
                self.skip_entry(inner);
                return Ok(true);
            }
            DirChainOutcome::Aborted => {
                self.report.cancelled = true;
                return Ok(false);
            }
        };
        let (target, needs_unlink) = match self.resolve_leaf(&inner, raw_target, true, meta)? {
            LeafOutcome::Write {
                target,
                needs_unlink,
            } => (target, needs_unlink),
            LeafOutcome::Skipped => {
                self.skip_entry(inner);
                return Ok(true);
            }
            LeafOutcome::Aborted => {
                self.report.cancelled = true;
                return Ok(false);
            }
        };
        let popped = validate_safe_symlink(
            self.dest_dir,
            &target,
            link_target,
            &self.traversed_by_dotdot,
        )?;
        if self.cancel.is_cancelled() {
            self.report.cancelled = true;
            return Ok(false);
        }
        if needs_unlink {
            fs::remove_file(&target)?;
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(link_target, &target)?;
        }
        self.traversed_by_dotdot.extend(popped);
        self.report.extracted.push(target);
        self.emit_progress(Some(inner.as_str().to_owned()));
        Ok(true)
    }

    fn resolve_leaf(
        &mut self,
        inner: &ArchivePath,
        target: PathBuf,
        is_symlink: bool,
        meta: IncomingMeta,
    ) -> Result<LeafOutcome, Error> {
        if let Some(resolver) = self.on_conflict.as_mut() {
            return resolve_leaf_interactive(
                resolver,
                LeafConflictArgs {
                    inner,
                    target,
                    is_symlink,
                    meta,
                    remaining_entries: self.remaining_entries,
                },
            );
        }
        let Ok(existing_meta) = fs::symlink_metadata(&target) else {
            return Ok(LeafOutcome::Write {
                target,
                needs_unlink: false,
            });
        };
        match self.options.conflict {
            ConflictPolicy::Overwrite => {
                if existing_meta.is_dir() && !existing_meta.file_type().is_symlink() {
                    return Err(Error::AlreadyExists(target));
                }
                Ok(LeafOutcome::Write {
                    target,
                    needs_unlink: is_symlink || existing_meta.file_type().is_symlink(),
                })
            }
            ConflictPolicy::Skip => Ok(LeafOutcome::Skipped),
            ConflictPolicy::Rename => Ok(LeafOutcome::Write {
                target: next_available_name(&target)?,
                needs_unlink: false,
            }),
            ConflictPolicy::Fail => Err(Error::AlreadyExists(target)),
        }
    }
}

/// Extracts a single archive entry into `dest_file` for read-only previews.
///
/// Enforces `max_bytes` strictly while streaming and deletes `dest_file` on any
/// error, limit violation, or cancellation.
///
/// # Errors
/// Returns an error if the format is unsupported, the entry does not exist, a
/// password is missing or wrong, `max_bytes` is exceeded, or `cancel` fires.
pub fn extract_single_to_file(
    archive_path: &Path,
    entry_path: &ArchivePath,
    dest_file: &Path,
    password: Option<&str>,
    max_bytes: u64,
    cancel: &CancellationToken,
) -> Result<u64, Error> {
    check_cancelled(cancel)?;
    let Some(format) = detect_format(archive_path)? else {
        return Err(Error::UnsupportedFormat(archive_path.display().to_string()));
    };
    if let Some(parent) = dest_file.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let result = match format {
        ArchiveFormat::Zip => formats::extract_single_zip(
            archive_path,
            entry_path,
            dest_file,
            password,
            max_bytes,
            cancel,
        ),
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarZst => formats::extract_single_tar(
            archive_path,
            format,
            entry_path,
            dest_file,
            max_bytes,
            cancel,
        ),
        ArchiveFormat::SevenZ => formats::extract_single_sevenz(
            archive_path,
            entry_path,
            dest_file,
            password,
            max_bytes,
            cancel,
        ),
        ArchiveFormat::SingleGz
        | ArchiveFormat::SingleBz2
        | ArchiveFormat::SingleXz
        | ArchiveFormat::SingleZst => formats::extract_single_stream(
            archive_path,
            format,
            entry_path,
            dest_file,
            max_bytes,
            cancel,
        ),
    };

    if result.is_err() {
        let _ = fs::remove_file(dest_file);
    }
    result
}

/// Extracts all entries from `archive_path` into `dest_dir`.
///
/// If `cancel` fires mid-extraction, the partial in-flight file is removed and
/// `Ok(report)` is returned with `report.cancelled == true`.
///
/// # Errors
/// Returns an error if the archive is unreadable, corrupt, encrypted without a
/// valid password, contains unsafe paths or symlinks, or breaches configured limits.
pub fn extract_all(
    archive_path: &Path,
    dest_dir: &Path,
    options: &ExtractOptions,
    cancel: &CancellationToken,
    progress: Option<&watch::Sender<Progress>>,
) -> Result<ExtractReport, Error> {
    extract_impl(
        archive_path,
        None,
        dest_dir,
        options,
        cancel,
        progress,
        None,
    )
}

/// Extracts all entries from `archive_path` into `dest_dir`, invoking `on_conflict`
/// synchronously whenever an entry or ancestor directory collides with an existing path.
///
/// # Errors
/// Returns an error if the archive is unreadable, corrupt, encrypted without a
/// valid password, contains unsafe paths or symlinks, receives an invalid rename
/// target, or breaches configured limits.
pub fn extract_all_with_conflicts(
    archive_path: &Path,
    dest_dir: &Path,
    options: &ExtractOptions,
    cancel: &CancellationToken,
    progress: Option<&watch::Sender<Progress>>,
    on_conflict: &mut dyn FnMut(&ExtractConflict) -> ExtractConflictDecision,
) -> Result<ExtractReport, Error> {
    extract_impl(
        archive_path,
        None,
        dest_dir,
        options,
        cancel,
        progress,
        Some(on_conflict),
    )
}

/// Extracts only the selected `entries` (and descendants when an entry names
/// a directory prefix) from `archive_path` into `dest_dir`.
///
/// If `cancel` fires mid-extraction, the partial in-flight file is removed and
/// `Ok(report)` is returned with `report.cancelled == true`.
///
/// # Errors
/// Returns an error if the archive is unreadable, corrupt, encrypted without a
/// valid password, contains unsafe paths or symlinks, or breaches configured limits.
pub fn extract_entries(
    archive_path: &Path,
    entries: &[ArchivePath],
    dest_dir: &Path,
    options: &ExtractOptions,
    cancel: &CancellationToken,
    progress: Option<&watch::Sender<Progress>>,
) -> Result<ExtractReport, Error> {
    let filter: HashSet<ArchivePath> = entries.iter().cloned().collect();
    extract_impl(
        archive_path,
        Some(&filter),
        dest_dir,
        options,
        cancel,
        progress,
        None,
    )
}

/// Extracts only the selected `entries` (and descendants when an entry names a
/// directory prefix) from `archive_path` into `dest_dir`, invoking `on_conflict`
/// synchronously whenever an entry or ancestor directory collides with an existing path.
///
/// # Errors
/// Returns an error if the archive is unreadable, corrupt, encrypted without a
/// valid password, contains unsafe paths or symlinks, receives an invalid rename
/// target, or breaches configured limits.
pub fn extract_entries_with_conflicts(
    archive_path: &Path,
    entries: &[ArchivePath],
    dest_dir: &Path,
    options: &ExtractOptions,
    cancel: &CancellationToken,
    progress: Option<&watch::Sender<Progress>>,
    on_conflict: &mut dyn FnMut(&ExtractConflict) -> ExtractConflictDecision,
) -> Result<ExtractReport, Error> {
    let filter: HashSet<ArchivePath> = entries.iter().cloned().collect();
    extract_impl(
        archive_path,
        Some(&filter),
        dest_dir,
        options,
        cancel,
        progress,
        Some(on_conflict),
    )
}

fn extract_impl(
    archive_path: &Path,
    filter: Option<&HashSet<ArchivePath>>,
    dest_dir: &Path,
    options: &ExtractOptions,
    cancel: &CancellationToken,
    progress: Option<&watch::Sender<Progress>>,
    on_conflict: Option<ConflictCallback<'_>>,
) -> Result<ExtractReport, Error> {
    let Some(format) = detect_format(archive_path)? else {
        return Err(Error::UnsupportedFormat(archive_path.display().to_string()));
    };
    let archive_file_size = fs::metadata(archive_path)?.len().max(1);
    fs::create_dir_all(dest_dir)?;

    let mut state = ExtractState {
        dest_dir,
        options,
        cancel,
        progress,
        filter,
        entries_total: filter.map_or(0, HashSet::len),
        remaining_entries: 0,
        bytes_done: 0,
        bytes_total: None,
        archive_file_size,
        traversed_by_dotdot: HashSet::new(),
        conflicts: ConflictState::default(),
        on_conflict,
        report: ExtractReport::default(),
    };
    if cancel.is_cancelled() {
        state.report.cancelled = true;
        return Ok(state.report);
    }

    match format {
        ArchiveFormat::Zip => formats::extract_all_zip(archive_path, &mut state)?,
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::TarXz
        | ArchiveFormat::TarZst => formats::extract_all_tar(archive_path, format, &mut state)?,
        ArchiveFormat::SevenZ => formats::extract_all_sevenz(archive_path, &mut state)?,
        ArchiveFormat::SingleGz
        | ArchiveFormat::SingleBz2
        | ArchiveFormat::SingleXz
        | ArchiveFormat::SingleZst => {
            formats::extract_all_single(archive_path, format, &mut state)?
        }
    }
    Ok(state.report)
}
