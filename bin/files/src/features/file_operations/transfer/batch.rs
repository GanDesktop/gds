//! Validated transfer batches and pre-flight directory checks.

use std::{
    collections::HashSet,
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use rustix::{
    fs::{AtFlags, FileType},
    io::Errno,
};
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use std::{
    fs::{self, File},
    io,
};

use super::super::names::{self, NamedTarget};
use super::{
    CollisionPolicy, DEFAULT_COPY_BUFFER_SIZE, Error, Item, Mode, PlannedEntry, Report, Request,
    TransferOutcome,
};

#[derive(Clone, Debug)]
pub struct Batch {
    mode: Mode,
    entries: Vec<PlannedEntry>,
    cancel: tokio_util::sync::CancellationToken,
    buffer_size: usize,
}

impl Batch {
    /// Freeze unique paths. Filesystem inspection and all transfer work happen in `execute`.
    ///
    /// # Errors
    /// Rejects empty selections, relative destinations and sources without an absolute named leaf.
    #[cfg(test)]
    pub fn new(request: Request) -> Result<Self, Error> {
        Self::named(request, Vec::new())
    }

    pub fn with_buffer_size(mut self, bytes: usize) -> Self {
        self.buffer_size = bytes.max(4096);
        self
    }

    /// Freeze the same request with explicit target leaves for some sources.
    ///
    /// Names outside `request.paths` are ignored, since they belong to a source
    /// that already succeeded. Duplicate target names are rejected here rather
    /// than turning into an implicit overwrite during execution.
    ///
    /// # Errors
    /// Rejects empty selections, relative destinations, sources without an absolute named leaf,
    /// invalid leaf names, and two sources that would share one target name.
    pub fn named(mut request: Request, targets: Vec<NamedTarget>) -> Result<Self, Error> {
        if !request.destination.is_absolute() {
            return Err(Error::InvalidDestination {
                path: request.destination,
            });
        }
        let mut seen = HashSet::new();
        for path in &request.paths {
            if !path.is_absolute()
                || !matches!(path.components().next_back(), Some(Component::Normal(_)))
            {
                return Err(Error::InvalidSource { path: path.clone() });
            }
        }
        request.paths.retain(|path| seen.insert(path.clone()));
        if request.paths.is_empty() {
            return Err(Error::EmptySelection);
        }
        let mut named = Vec::with_capacity(targets.len());
        let mut sources = HashSet::new();
        for target in targets {
            if !request.paths.contains(&target.source) || !sources.insert(target.source.clone()) {
                continue;
            }
            names::validate(&target.name).map_err(|source| Error::InvalidName {
                path: target.source.clone(),
                source,
            })?;
            if named
                .iter()
                .any(|existing: &NamedTarget| existing.name == target.name)
            {
                return Err(Error::DuplicateName {
                    name: target.name.to_string_lossy().escape_debug().to_string(),
                });
            }
            named.push(target);
        }
        let entries = request
            .paths
            .into_iter()
            .map(|source| {
                let target_name = names::target_name(&source, &named).to_owned();
                PlannedEntry {
                    source,
                    destination_dir: request.destination.clone(),
                    target_name,
                    policy: CollisionPolicy::Fail,
                }
            })
            .collect();
        Self::planned(request.mode, entries)
    }

    /// Freeze an explicit list of planned entries, each with its own destination directory, target
    /// leaf name, and collision policy.
    ///
    /// # Errors
    /// Rejects empty lists, relative paths, invalid leaf names, and two entries targeting the same
    /// `(destination_dir, target_name)`.
    pub fn planned(mode: Mode, entries: Vec<PlannedEntry>) -> Result<Self, Error> {
        if entries.is_empty() {
            return Err(Error::EmptySelection);
        }
        let mut planned_targets: HashSet<(PathBuf, OsString)> = HashSet::new();
        for entry in &entries {
            if !entry.destination_dir.is_absolute() {
                return Err(Error::InvalidDestination {
                    path: entry.destination_dir.clone(),
                });
            }
            if !entry.source.is_absolute()
                || !matches!(
                    entry.source.components().next_back(),
                    Some(Component::Normal(_))
                )
            {
                return Err(Error::InvalidSource {
                    path: entry.source.clone(),
                });
            }
            names::validate(&entry.target_name).map_err(|source| Error::InvalidName {
                path: entry.source.clone(),
                source,
            })?;
            if !planned_targets.insert((entry.destination_dir.clone(), entry.target_name.clone())) {
                return Err(Error::DuplicateName {
                    name: entry
                        .target_name
                        .to_string_lossy()
                        .escape_debug()
                        .to_string(),
                });
            }
        }
        Ok(Self {
            mode,
            entries,
            cancel: tokio_util::sync::CancellationToken::new(),
            buffer_size: DEFAULT_COPY_BUFFER_SIZE,
        })
    }

    /// Run on a background executor. Each item retains its own outcome and original paths.
    pub fn execute_cancellable(mut self, cancel: tokio_util::sync::CancellationToken) -> Report {
        self.cancel = cancel;
        self.execute()
    }

    pub fn execute(self) -> Report {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            self.execute_local()
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        {
            let Batch { mode, entries, .. } = self;
            let items = entries
                .into_iter()
                .map(|entry| {
                    let destination = entry.destination_dir.join(&entry.target_name);
                    Item {
                        source: entry.source,
                        destination,
                        policy: entry.policy,
                        outcome: TransferOutcome::Failed(Error::UnsupportedPlatform),
                    }
                })
                .collect();
            Report { mode, items }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn execute_local(self) -> Report {
        let Batch {
            mode,
            entries,
            cancel,
            buffer_size,
        } = self;
        let items = entries
            .into_iter()
            .map(|entry| {
                let destination = entry.destination_dir.join(&entry.target_name);
                let mut item = Item {
                    source: entry.source,
                    destination,
                    policy: entry.policy,
                    outcome: TransferOutcome::Failed(Error::Cancelled),
                };
                let source_invalidation =
                    (mode == Mode::Move && !cancel.is_cancelled()).then(|| {
                        gds::service::file_inspection::ThumbnailInvalidation::capture(&item.source)
                    });
                item.outcome = if cancel.is_cancelled() {
                    TransferOutcome::Failed(Error::Cancelled)
                } else {
                    item.transfer(mode, buffer_size, &cancel)
                };
                if item.outcome.is_ok()
                    && let Some(invalidation) = source_invalidation
                {
                    invalidation.invalidate();
                }
                if item.outcome.was_replaced() {
                    gds::service::file_inspection::invalidate_thumbnail_cache(&item.destination);
                }
                item
            })
            .collect();
        Report { mode, items }
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub(super) fn resolve_source_parent(source: &Path) -> Result<(PathBuf, fs::Metadata), Error> {
    let parent = source.parent().ok_or_else(|| Error::InvalidSource {
        path: source.to_owned(),
    })?;
    let leaf = source.file_name().ok_or_else(|| Error::InvalidSource {
        path: source.to_owned(),
    })?;
    let canonical_source = parent
        .canonicalize()
        .map_err(|error| Error::filesystem("resolve source parent", parent, error))?
        .join(leaf);
    let metadata = fs::symlink_metadata(&canonical_source)
        .map_err(|error| Error::filesystem("inspect source", source, error))?;
    Ok((canonical_source, metadata))
}

/// Checks whether transferring directory `source` into `destination_dir` would place it into
/// itself or one of its descendants (resolving canonical parent paths).
///
/// # Errors
/// Returns [`Error::IntoSelf`] when `destination_dir` resolves inside `source`, or filesystem
/// inspection errors if paths cannot be resolved.
pub fn check_into_self(source: &Path, destination_dir: &Path) -> Result<(), Error> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        let (canonical_source, metadata) = resolve_source_parent(source)?;
        let canonical_dir = destination_dir
            .canonicalize()
            .map_err(|error| Error::filesystem("resolve destination", destination_dir, error))?;
        if metadata.is_dir() && canonical_dir.starts_with(&canonical_source) {
            return Err(Error::IntoSelf {
                path: destination_dir.to_owned(),
            });
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = (source, destination_dir);
        Err(Error::UnsupportedPlatform)
    }
}

/// Removes `path` via `unlinkat(..., REMOVEDIR)` only when it is still an empty real directory.
///
/// Returns `Ok(true)` if removed, `Ok(false)` if already gone or non-empty (preserving skipped or
/// concurrently added children), and `Err` on unexpected filesystem failures.
///
/// # Errors
/// Propagates permission or I/O errors other than `ENOENT`, `ENOTEMPTY`, `EEXIST`, or `ENOTDIR`.
pub fn remove_empty_dir_if_empty(path: &Path) -> Result<bool, Error> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        let parent_path = path.parent().ok_or_else(|| Error::InvalidSource {
            path: path.to_owned(),
        })?;
        let leaf = path.file_name().ok_or_else(|| Error::InvalidSource {
            path: path.to_owned(),
        })?;
        let parent = match File::open(parent_path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(Error::filesystem("open directory parent", path, error)),
        };
        let stat = match rustix::fs::statat(&parent, leaf, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(false),
            Err(error) => {
                return Err(Error::filesystem(
                    "inspect merged source directory",
                    path,
                    error,
                ));
            }
        };
        if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
            return Ok(false);
        }
        match rustix::fs::unlinkat(&parent, leaf, AtFlags::REMOVEDIR) {
            Ok(()) => Ok(true),
            Err(Errno::NOENT | Errno::NOTEMPTY | Errno::EXIST | Errno::NOTDIR) => Ok(false),
            Err(error) => Err(Error::filesystem(
                "remove empty merged directory",
                path,
                error,
            )),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = path;
        Err(Error::UnsupportedPlatform)
    }
}
