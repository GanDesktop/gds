mod watching;
pub(crate) use watching::Watching;
mod children;
mod content;
mod details;
mod enrich;
mod identity;
mod inspection;
mod permissions;

pub use self::children::{ChildCount, DEFAULT_CHILD_COUNT_LIMIT};
pub(crate) use self::content::descriptions as mime_descriptions;
pub(crate) use self::content::{MimeCatalog, MimeGeneration};
pub(crate) fn content_type_from_filename(name: &OsStr) -> Option<ContentType> {
    MimeGeneration::current().detect_from_name(name)
}
pub use self::details::*;
pub use self::enrich::*;
pub use self::permissions::Permissions;
pub use self::watching::{DEFAULT_WATCH_DEBOUNCE_MS, DEFAULT_WATCH_INCREMENTAL_LIMIT};

use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs::{self, DirEntry, FileType},
    io,
    ops::Deref,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

/// Upper bound on `.hidden` file bytes read per directory so malformed or huge files cannot stall listings.
const MAX_DOT_HIDDEN_BYTES: u64 = 256 * 1024;
const DOT_HIDDEN_FILE: &str = ".hidden";

use tokio_util::sync::CancellationToken;

use self::identity::IdentityCache;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadOptions {
    pub show_hidden: bool,
}

/// Elapsed milliseconds before emitting the first progressive directory snapshot.
pub const DEFAULT_STREAM_INITIAL_DELAY_MS: u64 = 150;

/// Minimum milliseconds between subsequent progressive directory snapshots.
pub const DEFAULT_STREAM_INTERVAL_MS: u64 = 250;

/// Minimum collected entries before emitting a progressive snapshot (`0` disables streaming).
pub const DEFAULT_STREAM_MIN_ENTRIES: usize = 200;

/// Time and item-count gates for progressive directory snapshots on slow storage (e.g. USB HDDs or FUSE mounts).
///
/// Scans that finish within `initial_delay` emit zero intermediate snapshots, preserving atomic
/// single-shot transitions on fast local SSDs. Setting `min_entries = 0` disables progressive emission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamOptions {
    pub initial_delay: Duration,
    pub interval: Duration,
    pub min_entries: usize,
}

impl Default for StreamOptions {
    fn default() -> Self {
        Self {
            initial_delay: Duration::from_millis(DEFAULT_STREAM_INITIAL_DELAY_MS),
            interval: Duration::from_millis(DEFAULT_STREAM_INTERVAL_MS),
            min_entries: DEFAULT_STREAM_MIN_ENTRIES,
        }
    }
}

/// Entry type captured with `lstat`; a symlink is never reported as its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    File,
    SymbolicLink,
    Other,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadDepth {
    Base,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Probe {
    Pending,
    Complete,
}

impl Probe {
    pub(super) const fn from_bool(complete: bool) -> Self {
        if complete {
            Self::Complete
        } else {
            Self::Pending
        }
    }

    pub(super) const fn is_complete(self) -> bool {
        matches!(self, Self::Complete)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ProbeState {
    pub(super) children: Probe,
    pub(super) content: Probe,
    pub(super) target: Probe,
    pub(super) desktop: Probe,
}

impl ProbeState {
    const fn complete() -> Self {
        Self {
            children: Probe::Complete,
            content: Probe::Complete,
            target: Probe::Complete,
            desktop: Probe::Complete,
        }
    }

    const fn from_full(kind: EntryKind) -> Self {
        Self {
            children: Probe::from_bool(matches!(kind, EntryKind::Directory)),
            content: Probe::from_bool(matches!(kind, EntryKind::File | EntryKind::SymbolicLink)),
            target: Probe::from_bool(matches!(kind, EntryKind::SymbolicLink)),
            desktop: Probe::Complete,
        }
    }

    fn from_base(kind: EntryKind, path: &Path, content_probed: bool) -> Self {
        let desktop = match kind {
            EntryKind::File => {
                Probe::from_bool(!gds::service::desktop::entry::is_desktop_file(path))
            }
            EntryKind::SymbolicLink => Probe::Pending,
            _ => Probe::Complete,
        };
        Self {
            children: Probe::Pending,
            content: Probe::from_bool(content_probed),
            target: Probe::Pending,
            desktop,
        }
    }

    #[cfg(test)]
    fn from_details(kind: EntryKind, path: &Path, details: &EntryDetails) -> Self {
        let desktop = details.desktop_entry.is_some()
            || !matches!(kind, EntryKind::File | EntryKind::SymbolicLink)
            || (kind == EntryKind::File && !gds::service::desktop::entry::is_desktop_file(path));
        Self {
            children: Probe::from_bool(details.children.is_some()),
            content: Probe::from_bool(details.content.is_some()),
            target: Probe::from_bool(details.target.is_some()),
            desktop: Probe::from_bool(desktop),
        }
    }
}

struct EntryBase {
    path: PathBuf,
    name: OsString,
    kind: EntryKind,
    size: Option<u64>,
    modified: Option<SystemTime>,
}

/// Shared immutable directory entry with O(1) cloning across snapshots and table rows.
#[derive(Debug, Clone)]
pub struct Entry(Arc<EntryData>);

#[derive(Debug, Clone)]
pub struct EntryData {
    pub(crate) mime_generation: MimeGeneration,
    pub path: PathBuf,
    pub name: OsString,
    /// Display only; filesystem operations must use `path` or `name`.
    pub display_name: String,
    pub kind: EntryKind,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub is_hidden: bool,
    /// Extra header metadata; empty when the platform or the filesystem cannot
    /// provide it, never a fabricated value.
    pub details: EntryDetails,
    /// Pre-lowercased display name for non-ASCII entries so filter matching avoids allocations.
    search_name: Option<Box<str>>,
    /// Whether `name` is valid UTF-8 so `display_name` ordering matches canonical raw-name order.
    name_is_utf8: bool,
    probes: ProbeState,
}

impl Deref for Entry {
    type Target = EntryData;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        // Internal probe bookkeeping and cached search text do not affect visible entry equality.
        Arc::ptr_eq(&self.0, &other.0)
            || (self.path == other.path
                && self.name == other.name
                && self.display_name == other.display_name
                && self.kind == other.kind
                && self.size == other.size
                && self.modified == other.modified
                && self.is_hidden == other.is_hidden
                && self.details == other.details)
    }
}

impl Eq for Entry {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarningOperation {
    Enumerate,
    Metadata,
    FileType,
    ModifiedTime,
}

#[derive(Debug, Clone)]
pub struct EntryWarning {
    /// The containing directory when enumeration failed before obtaining a name.
    pub path: PathBuf,
    pub operation: WarningOperation,
    pub source: Arc<io::Error>,
}

#[derive(Debug, Clone)]
pub struct DirectorySnapshot {
    pub(crate) mime_generation: MimeGeneration,
    pub path: PathBuf,
    pub entries: Arc<[Entry]>,
    pub warnings: Vec<EntryWarning>,
    pub options: ReadOptions,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Task(#[from] gds::service::task_manager::Error),
    #[error("directory read cancelled")]
    Cancelled,
    #[error("cannot determine the working directory: {source}")]
    WorkingDirectory {
        #[source]
        source: io::Error,
    },
    #[error("cannot open directory {path}: {source}")]
    OpenDirectory {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

impl Error {
    pub fn is_cancelled(&self) -> bool {
        match self {
            Self::Cancelled => true,
            Self::Task(gds::service::task_manager::Error::Closed(_)) => true,
            Self::Task(gds::service::task_manager::Error::Join(error)) => error.is_cancelled(),
            _ => false,
        }
    }
}

/// Read one local directory. Run this function on a background executor, not in rendering.
///
/// Entries are sorted directories-first, then by their original OS names. Child
/// symlinks are classified without following them, including dangling links.
/// Opening an explicitly requested directory symlink is allowed.
///
/// Owner, group, permission, content details and the bounded direct child count
/// are collected here as well; the content probe reads only a bounded header and
/// fails back to the extension without dropping the entry.
///
/// # Errors
/// Returns an error when the working directory cannot be resolved or the target
/// cannot be opened. Failures after opening are retained in `warnings`; entries
/// with unavailable metadata remain present rather than appearing deleted.
#[cfg(test)]
pub fn read_directory(path: &Path, options: ReadOptions) -> Result<DirectorySnapshot, Error> {
    let cancel = CancellationToken::new();
    read_directory_cancellable(path, options, &cancel)
}

/// Read one local directory with full detail and periodic cancellation checkpoints.
///
/// # Errors
/// Returns [`Error::Cancelled`] when `cancel` is triggered, or an open/working-directory
/// error when the target directory cannot be opened.
#[cfg(test)]
pub fn read_directory_cancellable(
    path: &Path,
    options: ReadOptions,
    cancel: &CancellationToken,
) -> Result<DirectorySnapshot, Error> {
    DirectorySnapshot::read(
        &MimeGeneration::fixture(),
        path,
        options,
        cancel,
        ReadDepth::Full,
        None,
    )
}

/// Read the base entries of one local directory without child-count, file-header, or
/// symlink-target probes so the initial listing renders without secondary I/O stalls.
///
/// # Errors
/// Returns [`Error::Cancelled`] when `cancel` is triggered, or an open/working-directory
/// error when the target directory cannot be opened.
pub(crate) fn read_directory_base_in(
    mime: &MimeGeneration,
    path: &Path,
    options: ReadOptions,
    cancel: &CancellationToken,
) -> Result<DirectorySnapshot, Error> {
    DirectorySnapshot::read(mime, path, options, cancel, ReadDepth::Base, None)
}

/// Read the base entries of one local directory, emitting time-gated progressive snapshots
/// through `on_progress` when enumeration exceeds [`StreamOptions::initial_delay`] and
/// [`StreamOptions::min_entries`].
///
/// # Errors
/// Returns [`Error::Cancelled`] when `cancel` is triggered, or an open/working-directory
/// error when the target directory cannot be opened.
pub(crate) fn read_directory_base_streaming_in(
    mime: &MimeGeneration,
    path: &Path,
    options: ReadOptions,
    stream: StreamOptions,
    cancel: &CancellationToken,
    mut on_progress: impl FnMut(Arc<DirectorySnapshot>),
) -> Result<DirectorySnapshot, Error> {
    let stream_hook = (stream.min_entries > 0).then_some((
        stream,
        &mut on_progress as &mut dyn FnMut(Arc<DirectorySnapshot>),
    ));
    DirectorySnapshot::read(mime, path, options, cancel, ReadDepth::Base, stream_hook)
}

impl DirectorySnapshot {
    /// Look up an entry by path in `O(log N)` using the snapshot's canonical sort order.
    pub fn entry_for_path(&self, path: &Path) -> Option<&Entry> {
        let name = path.file_name().unwrap_or(path.as_os_str());
        for is_directory in [false, true] {
            if let Ok(index) = self.entries.binary_search_by(|entry| {
                is_directory
                    .cmp(&(entry.kind == EntryKind::Directory))
                    .then_with(|| entry.name.as_os_str().cmp(name))
                    .then_with(|| entry.path.as_os_str().cmp(path.as_os_str()))
            }) {
                return self.entries.get(index);
            }
        }
        None
    }

    fn read(
        mime: &MimeGeneration,
        path: &Path,
        options: ReadOptions,
        cancel: &CancellationToken,
        depth: ReadDepth,
        stream: Option<(StreamOptions, &mut dyn FnMut(Arc<Self>))>,
    ) -> Result<Self, Error> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|source| Error::WorkingDirectory { source })?
                .join(path)
        };
        let entries = fs::read_dir(&path).map_err(|source| Error::OpenDirectory {
            path: path.clone(),
            source,
        })?;
        Self::collect(mime, path, entries, options, cancel, depth, stream)
    }

    fn collect(
        mime: &MimeGeneration,
        path: PathBuf,
        entries: impl Iterator<Item = io::Result<DirEntry>>,
        options: ReadOptions,
        cancel: &CancellationToken,
        depth: ReadDepth,
        mut stream: Option<(StreamOptions, &mut dyn FnMut(Arc<Self>))>,
    ) -> Result<Self, Error> {
        let mut collected = Vec::new();
        let mut warnings = Vec::new();
        let mut identities = IdentityCache::new();
        let mut mime_xattr_supported = true;
        let dot_hidden = read_hidden_names(&path);
        let mut next_emit_at = stream
            .as_ref()
            .map(|(opts, _)| Instant::now() + opts.initial_delay);
        let mut last_emitted_len = 0usize;
        for result in entries {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            match result {
                Ok(entry) => {
                    let entry_name = entry.file_name();
                    let hidden = is_entry_hidden(&entry_name, &dot_hidden);
                    if !options.show_hidden && hidden {
                        continue;
                    }
                    // Emit before `lstat` on the next unhidden entry so a partial snapshot is
                    // never emitted redundantly after the final directory item.
                    if let (Some((opts, on_progress)), Some(deadline)) =
                        (stream.as_mut(), next_emit_at)
                        && collected.len() >= opts.min_entries
                        && collected.len() > last_emitted_len
                        && Instant::now() >= deadline
                    {
                        collected.sort_by(Entry::canonical_order);
                        on_progress(Arc::new(Self {
                            mime_generation: mime.clone(),
                            path: path.clone(),
                            entries: collected.as_slice().into(),
                            warnings: Vec::new(),
                            options,
                        }));
                        last_emitted_len = collected.len();
                        next_emit_at = Some(Instant::now() + opts.interval);
                    }
                    let item = match depth {
                        ReadDepth::Full => {
                            Entry::from_dir_entry(mime, entry, &mut identities, &mut warnings)
                        }
                        ReadDepth::Base => Entry::from_dir_entry_base(
                            mime,
                            entry,
                            &mut identities,
                            &mut warnings,
                            &mut mime_xattr_supported,
                        ),
                    }
                    .with_hidden(hidden);
                    collected.push(item);
                }
                Err(error) => warnings.push(EntryWarning {
                    path: path.clone(),
                    operation: WarningOperation::Enumerate,
                    source: error.into(),
                }),
            }
        }
        collected.sort_by(Entry::canonical_order);
        Ok(Self {
            mime_generation: mime.clone(),
            path,
            entries: collected.into(),
            warnings,
            options,
        })
    }
}

impl Entry {
    #[cfg(test)]
    pub fn new(
        path: PathBuf,
        name: OsString,
        kind: EntryKind,
        size: Option<u64>,
        modified: Option<SystemTime>,
        details: EntryDetails,
    ) -> Self {
        let probes = ProbeState::from_details(kind, &path, &details);
        Self::from_parts(
            &MimeGeneration::fixture_empty(),
            EntryBase {
                path,
                name,
                kind,
                size,
                modified,
            },
            details,
            probes,
        )
    }

    /// Construct a lightweight local directory entry without blocking filesystem I/O,
    /// used for pure ancestor container rows in recursive search trees.
    pub(crate) fn synthetic_directory(mime: &MimeGeneration, path: PathBuf) -> Self {
        let name = path
            .file_name()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| path.as_os_str().to_owned());
        Self::from_parts(
            mime,
            EntryBase {
                path,
                name,
                kind: EntryKind::Directory,
                size: None,
                modified: None,
            },
            EntryDetails::default(),
            ProbeState::complete(),
        )
    }

    /// Whether this entry is a directory, or a symbolic link whose resolved target is a directory.
    #[must_use]
    pub fn is_directory_target(&self) -> bool {
        match self.kind {
            EntryKind::Directory => true,
            EntryKind::SymbolicLink => matches!(
                self.details.target.as_ref(),
                Some(LinkTarget::Resolved {
                    kind: EntryKind::Directory,
                    ..
                })
            ),
            _ => false,
        }
    }

    /// User-visible label: localized `Name` for trusted `.desktop` launchers,
    /// otherwise the raw filesystem `display_name`.
    #[must_use]
    pub fn label(&self) -> &str {
        if let Some(info) = self.details.desktop_entry.as_ref()
            && info.trust.is_trusted()
        {
            return &info.localized_name;
        }
        &self.display_name
    }

    /// Whether [`Self::label`] matches the raw OS `name` bytes so `DirectorySnapshot`'s
    /// canonical directories-first ascending-name order matches ascending `Key::Name` sorting.
    #[must_use]
    pub fn label_matches_name(&self) -> bool {
        self.name_is_utf8
            && self
                .details
                .desktop_entry
                .as_ref()
                .is_none_or(|info| !info.trust.is_trusted())
    }

    /// Parsed `.desktop` metadata when this entry is a valid `.desktop` launcher.
    #[must_use]
    pub fn desktop_entry(&self) -> Option<&DesktopEntryInfo> {
        self.details.desktop_entry.as_ref()
    }

    /// Whether this entry (or its symlink target) represents a `.desktop` launcher file.
    #[must_use]
    pub fn is_desktop_file(&self) -> bool {
        if self.details.desktop_entry.is_some() {
            return true;
        }
        match self.kind {
            EntryKind::File => gds::service::desktop::entry::is_desktop_file(&self.path),
            EntryKind::SymbolicLink => match self.details.target.as_ref() {
                Some(LinkTarget::Resolved {
                    kind: EntryKind::File,
                    content,
                }) => {
                    gds::service::desktop::entry::is_desktop_file(&self.path)
                        || content
                            .as_ref()
                            .is_some_and(|ct| ct.mime.as_deref() == Some("application/x-desktop"))
                }
                Some(_) => false,
                None => gds::service::desktop::entry::is_desktop_file(&self.path),
            },
            _ => false,
        }
    }

    /// Match `display_name` (and localized `Name` for trusted `.desktop` entries)
    /// against a pre-lowercased substring filter without per-keystroke allocations.
    pub fn matches_filter(&self, lowercase_filter: &str) -> bool {
        if lowercase_filter.is_empty() {
            return true;
        }
        if text_contains_lowercased(
            &self.display_name,
            self.search_name.as_deref(),
            lowercase_filter,
        ) {
            return true;
        }
        self.details
            .desktop_entry
            .as_ref()
            .filter(|info| info.trust.is_trusted())
            .is_some_and(|info| {
                text_contains_lowercased(
                    &info.localized_name,
                    info.search_name.as_deref(),
                    lowercase_filter,
                )
            })
    }

    /// Match the start of `display_name` (or localized `Name` for trusted `.desktop`
    /// entries) against a pre-lowercased prefix without per-keystroke allocations.
    pub fn matches_prefix(&self, lowercase_prefix: &str) -> bool {
        if lowercase_prefix.is_empty() {
            return false;
        }
        if text_starts_with_lowercased(
            &self.display_name,
            self.search_name.as_deref(),
            lowercase_prefix,
        ) {
            return true;
        }
        self.details
            .desktop_entry
            .as_ref()
            .filter(|info| info.trust.is_trusted())
            .is_some_and(|info| {
                text_starts_with_lowercased(
                    &info.localized_name,
                    info.search_name.as_deref(),
                    lowercase_prefix,
                )
            })
    }

    pub(super) fn canonical_order(left: &Self, right: &Self) -> std::cmp::Ordering {
        (right.kind == EntryKind::Directory)
            .cmp(&(left.kind == EntryKind::Directory))
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.path.as_os_str().cmp(right.path.as_os_str()))
    }

    fn from_parts(
        mime: &MimeGeneration,
        base: EntryBase,
        details: EntryDetails,
        probes: ProbeState,
    ) -> Self {
        let (display_name, name_is_utf8) = match base.name.to_str() {
            Some(valid) => (valid.to_owned(), true),
            None => (base.name.to_string_lossy().into_owned(), false),
        };
        let search_name =
            (!display_name.is_ascii()).then(|| display_name.to_lowercase().into_boxed_str());
        let is_hidden = base.name.as_encoded_bytes().starts_with(b".");
        Self(Arc::new(EntryData {
            mime_generation: mime.clone(),
            path: base.path,
            name: base.name,
            display_name,
            kind: base.kind,
            size: base.size,
            modified: base.modified,
            is_hidden,
            details,
            search_name,
            name_is_utf8,
            probes,
        }))
    }

    fn from_dir_entry(
        mime: &MimeGeneration,
        entry: DirEntry,
        identities: &mut IdentityCache,
        warnings: &mut Vec<EntryWarning>,
    ) -> Self {
        let mut xattr_supported = true;
        Self::read_dir_entry(
            mime,
            entry,
            identities,
            warnings,
            ReadDepth::Full,
            &mut xattr_supported,
        )
    }

    fn from_dir_entry_base(
        mime: &MimeGeneration,
        entry: DirEntry,
        identities: &mut IdentityCache,
        warnings: &mut Vec<EntryWarning>,
        mime_xattr_supported: &mut bool,
    ) -> Self {
        Self::read_dir_entry(
            mime,
            entry,
            identities,
            warnings,
            ReadDepth::Base,
            mime_xattr_supported,
        )
    }

    fn read_dir_entry(
        mime: &MimeGeneration,
        entry: DirEntry,
        identities: &mut IdentityCache,
        warnings: &mut Vec<EntryWarning>,
        depth: ReadDepth,
        mime_xattr_supported: &mut bool,
    ) -> Self {
        let path = entry.path();
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                let modified = match metadata.modified() {
                    Ok(modified) => Some(modified),
                    Err(error) => {
                        warnings.push(EntryWarning {
                            path: path.clone(),
                            operation: WarningOperation::ModifiedTime,
                            source: error.into(),
                        });
                        None
                    }
                };
                match depth {
                    ReadDepth::Full => {
                        Self::from_metadata(mime, &path, &metadata, modified, identities)
                    }
                    ReadDepth::Base => Self::from_base_metadata(
                        mime,
                        &path,
                        &metadata,
                        modified,
                        identities,
                        mime_xattr_supported,
                    ),
                }
            }
            Err(error) => {
                warnings.push(EntryWarning {
                    path: path.clone(),
                    operation: WarningOperation::Metadata,
                    source: error.into(),
                });
                // DirEntry may still provide a type captured during enumeration.
                let kind = match entry.file_type() {
                    Ok(file_type) => EntryKind::from(file_type),
                    Err(error) => {
                        warnings.push(EntryWarning {
                            path: path.clone(),
                            operation: WarningOperation::FileType,
                            source: error.into(),
                        });
                        EntryKind::Unknown
                    }
                };
                let name = entry.file_name();
                Self::from_parts(
                    mime,
                    EntryBase {
                        path,
                        name,
                        kind,
                        size: None,
                        modified: None,
                    },
                    EntryDetails::default(),
                    ProbeState::complete(),
                )
            }
        }
    }

    /// Read one item's properties, including a filesystem root.
    ///
    /// # Errors
    /// Reports metadata failures for the requested path.
    #[cfg(any(test, feature = "files-e2e"))]
    pub fn inspect(path: &Path) -> io::Result<Self> {
        #[cfg(test)]
        let generation = MimeGeneration::fixture();
        #[cfg(not(test))]
        let generation = MimeGeneration::current();
        Self::inspect_in(&generation, path)
    }

    pub(crate) fn inspect_in(mime: &MimeGeneration, path: &Path) -> io::Result<Self> {
        Self::inspect_with_locale(mime, path, None)
    }

    /// Read one item's properties using an explicit preferred locale for `.desktop` metadata.
    ///
    /// # Errors
    /// Reports metadata failures for the requested path.
    pub fn inspect_with_locale(
        mime: &MimeGeneration,
        path: &Path,
        preferred_locale: Option<&str>,
    ) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        Ok(Self::from_metadata_with_locale(
            mime,
            path,
            &metadata,
            metadata.modified().ok(),
            &mut IdentityCache::new(),
            preferred_locale,
        ))
    }

    /// Read one item's base metadata without child-count, file-header, or
    /// symlink-target probes.
    ///
    /// # Errors
    /// Reports metadata failures for the requested path.
    pub(crate) fn inspect_base_with_identities(
        mime: &MimeGeneration,
        path: &Path,
        identities: &mut IdentityCache,
    ) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        let mut mime_xattr_supported = true;
        Ok(Self::from_base_metadata(
            mime,
            path,
            &metadata,
            metadata.modified().ok(),
            identities,
            &mut mime_xattr_supported,
        ))
    }
}

/// Reusable per-thread base metadata inspector for batch operations such as recursive search.
pub(crate) struct BaseInspector {
    mime: MimeGeneration,
    identities: IdentityCache,
    mime_xattr_supported: bool,
}

impl BaseInspector {
    pub(crate) fn new(mime: MimeGeneration) -> Self {
        Self {
            mime,
            identities: IdentityCache::new(),
            mime_xattr_supported: true,
        }
    }

    /// Inspect `path` using `lstat` without child-count, file-header, or symlink-target probes.
    ///
    /// # Errors
    /// Reports metadata failures for `path`.
    pub(crate) fn inspect(&mut self, path: &Path) -> io::Result<Entry> {
        let metadata = fs::symlink_metadata(path)?;
        Ok(Entry::from_base_metadata(
            &self.mime,
            path,
            &metadata,
            metadata.modified().ok(),
            &mut self.identities,
            &mut self.mime_xattr_supported,
        ))
    }
}

impl Entry {
    /// Preserve already-probed secondary metadata from `previous` when the entry's
    /// identity, kind, size, modification time, and metadata change time still match.
    pub(crate) fn with_reused_probes(mut self, previous: &Self) -> Self {
        self.reuse_probes(previous);
        self
    }

    pub(super) fn with_hidden(mut self, hidden: bool) -> Self {
        if self.is_hidden != hidden {
            Arc::make_mut(&mut self.0).is_hidden = hidden;
        }
        self
    }

    pub(crate) fn reuse_probes(&mut self, previous: &Self) {
        if !self.mime_generation.same(&previous.mime_generation)
            || self.kind == EntryKind::SymbolicLink
            || (self.modified.is_none() && self.details.changed.is_none())
            || self.path != previous.path
            || self.name != previous.name
            || self.display_name != previous.display_name
            || self.kind != previous.kind
            || self.size != previous.size
            || self.modified != previous.modified
            || self.is_hidden != previous.is_hidden
            || self.details.changed != previous.details.changed
            || self.details.created != previous.details.created
            || self.details.owner != previous.details.owner
            || self.details.group != previous.details.group
            || self.details.permissions != previous.details.permissions
            || self.details.read_only != previous.details.read_only
        {
            return;
        }
        if self.details.accessed == previous.details.accessed {
            *self = previous.clone();
            return;
        }
        let data = Arc::make_mut(&mut self.0);
        match data.kind {
            EntryKind::Directory => {
                data.details.children = previous.details.children;
                data.probes.children = previous.probes.children;
            }
            EntryKind::File => {
                data.details.content = previous.details.content.clone();
                data.probes.content = previous.probes.content;
                data.details.desktop_entry = previous.details.desktop_entry.clone();
                data.probes.desktop = previous.probes.desktop;
            }
            EntryKind::SymbolicLink | EntryKind::Other | EntryKind::Unknown => (),
        }
    }

    fn from_metadata(
        mime: &MimeGeneration,
        path: &Path,
        metadata: &fs::Metadata,
        modified: Option<SystemTime>,
        identities: &mut IdentityCache,
    ) -> Self {
        Self::from_metadata_with_locale(mime, path, metadata, modified, identities, None)
    }

    fn from_metadata_with_locale(
        mime: &MimeGeneration,
        path: &Path,
        metadata: &fs::Metadata,
        modified: Option<SystemTime>,
        identities: &mut IdentityCache,
        preferred_locale: Option<&str>,
    ) -> Self {
        let name = path.file_name().unwrap_or(path.as_os_str()).to_owned();
        let kind = EntryKind::from(metadata.file_type());
        // Sample access time before any content probe. Unavailable metadata never
        // reaches this constructor, so those entries remain unenriched.
        let mut details = EntryDetails::from_metadata(metadata, identities);
        match kind {
            EntryKind::Directory => details.children = ChildCount::from_path(path),
            EntryKind::File => {
                details.content = mime.detect(&name, path);
                if gds::service::desktop::entry::is_desktop_file(path) {
                    details.desktop_entry = probe_desktop_entry(path, preferred_locale);
                }
            }
            EntryKind::SymbolicLink => {
                let target = LinkTarget::from_path(mime, path);
                if is_desktop_symlink_target(path, Some(&target)) {
                    details.desktop_entry = probe_desktop_entry(path, preferred_locale);
                }
                details.target = Some(target);
            }
            _ => (),
        }
        Self::from_parts(
            mime,
            EntryBase {
                path: path.to_owned(),
                name,
                kind,
                size: (kind == EntryKind::File).then_some(metadata.len()),
                modified,
            },
            details,
            ProbeState::from_full(kind),
        )
    }

    fn from_base_metadata(
        mime: &MimeGeneration,
        path: &Path,
        metadata: &fs::Metadata,
        modified: Option<SystemTime>,
        identities: &mut IdentityCache,
        mime_xattr_supported: &mut bool,
    ) -> Self {
        let name = path.file_name().unwrap_or(path.as_os_str()).to_owned();
        let kind = EntryKind::from(metadata.file_type());
        let mut details = EntryDetails::from_metadata(metadata, identities);
        let (content, content_probed) = if kind == EntryKind::File {
            mime.classify_file_base(&name, path, mime_xattr_supported)
                .into_parts()
        } else {
            (None, false)
        };
        details.content = content;
        let probes = ProbeState::from_base(kind, path, content_probed);
        Self::from_parts(
            mime,
            EntryBase {
                path: path.to_owned(),
                name,
                kind,
                size: (kind == EntryKind::File).then_some(metadata.len()),
                modified,
            },
            details,
            probes,
        )
    }
}

/// Whether a symlink at `path` resolves to a regular `.desktop` launcher file
/// (either via its own `.desktop` link name or its canonical target's `.desktop` name).
pub(super) fn is_desktop_symlink_target(path: &Path, target: Option<&LinkTarget>) -> bool {
    matches!(
        target,
        Some(LinkTarget::Resolved {
            kind: EntryKind::File,
            ..
        })
    ) && (gds::service::desktop::entry::is_desktop_file(path)
        || fs::canonicalize(path)
            .is_ok_and(|resolved| gds::service::desktop::entry::is_desktop_file(&resolved)))
}

pub(super) fn probe_desktop_entry(
    path: &Path,
    preferred_locale: Option<&str>,
) -> Option<DesktopEntryInfo> {
    gds::service::desktop::DesktopEntryFile::from_path(path, preferred_locale)
        .ok()
        .map(|parsed| DesktopEntryInfo::from_parsed(&parsed))
}

pub(crate) fn str_contains_lowercased(raw: &str, lowercase_filter: &str) -> bool {
    if lowercase_filter.is_empty() {
        return true;
    }
    if raw.is_ascii() && lowercase_filter.is_ascii() {
        raw.as_bytes()
            .windows(lowercase_filter.len())
            .any(|window| window.eq_ignore_ascii_case(lowercase_filter.as_bytes()))
    } else {
        raw.to_lowercase().contains(lowercase_filter)
    }
}

pub(crate) fn str_starts_with_lowercased(raw: &str, lowercase_prefix: &str) -> bool {
    if raw.is_ascii() {
        lowercase_prefix.is_ascii()
            && raw
                .as_bytes()
                .get(..lowercase_prefix.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(lowercase_prefix.as_bytes()))
    } else {
        raw.to_lowercase().starts_with(lowercase_prefix)
    }
}

fn text_contains_lowercased(raw: &str, lowercased: Option<&str>, lowercase_filter: &str) -> bool {
    if lowercase_filter.is_empty() {
        return true;
    }
    if raw.is_ascii() && lowercase_filter.is_ascii() {
        raw.as_bytes()
            .windows(lowercase_filter.len())
            .any(|window| window.eq_ignore_ascii_case(lowercase_filter.as_bytes()))
    } else {
        lowercased.unwrap_or(raw).contains(lowercase_filter)
    }
}

fn text_starts_with_lowercased(
    raw: &str,
    lowercased: Option<&str>,
    lowercase_prefix: &str,
) -> bool {
    if raw.is_ascii() {
        lowercase_prefix.is_ascii()
            && raw
                .as_bytes()
                .get(..lowercase_prefix.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(lowercase_prefix.as_bytes()))
    } else {
        lowercased.unwrap_or(raw).starts_with(lowercase_prefix)
    }
}

impl LinkTarget {
    /// Classify a symlink target for display without turning the link into its target.
    pub(super) fn from_path(mime: &MimeGeneration, path: &Path) -> Self {
        Self::inspect(mime, path, ReadDepth::Full).0
    }

    /// Classify a symlink target without reading the target file's header bytes.
    /// Returns the target state and whether its content classification is complete.
    pub(crate) fn from_path_base(mime: &MimeGeneration, path: &Path) -> (Self, bool) {
        Self::inspect(mime, path, ReadDepth::Base)
    }

    fn inspect(mime: &MimeGeneration, path: &Path, depth: ReadDepth) -> (Self, bool) {
        let target_name = fs::read_link(path)
            .ok()
            .and_then(|target| target.file_name().map(|name| name.to_os_string()));
        match fs::metadata(path) {
            Ok(metadata) => {
                let kind = EntryKind::from(metadata.file_type());
                let (content, content_probed) = match kind {
                    EntryKind::File => {
                        let name = target_name.as_deref().unwrap_or(path.as_os_str());
                        match depth {
                            ReadDepth::Full => (mime.detect(name, path), true),
                            ReadDepth::Base => {
                                let mut mime_xattr_supported = true;
                                mime.classify_file_base(name, path, &mut mime_xattr_supported)
                                    .into_parts()
                            }
                        }
                    }
                    _ => (None, true),
                };
                (Self::Resolved { kind, content }, content_probed)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Self::Broken, true),
            Err(_) => (Self::Unreachable, true),
        }
    }
}

impl From<FileType> for EntryKind {
    fn from(file_type: FileType) -> Self {
        if file_type.is_symlink() {
            Self::SymbolicLink
        } else if file_type.is_dir() {
            Self::Directory
        } else if file_type.is_file() {
            Self::File
        } else {
            Self::Other
        }
    }
}

/// Read direct child names listed in a directory's FreeDesktop `.hidden` file.
///
/// Only regular files within [`MAX_DOT_HIDDEN_BYTES`] are read. Blank lines, `.`, `..`, and
/// entries containing path separators or NUL bytes are ignored.
pub(super) fn read_hidden_names(directory: &Path) -> HashSet<OsString> {
    let path = directory.join(DOT_HIDDEN_FILE);
    let Ok(read) = gds::persistence::regular_file::read_prefix(
        &path,
        MAX_DOT_HIDDEN_BYTES,
        gds::persistence::regular_file::SymlinkPolicy::Follow,
    ) else {
        return HashSet::new();
    };
    parse_hidden_names(&read.contents)
}

fn parse_hidden_names(raw: &[u8]) -> HashSet<OsString> {
    let mut names = HashSet::new();
    for line in raw.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty()
            || line == b"."
            || line == b".."
            || line.contains(&b'/')
            || line.contains(&0)
        {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt as _;
            names.insert(OsString::from_vec(line.to_vec()));
        }
        #[cfg(not(unix))]
        {
            if let Ok(text) = std::str::from_utf8(line)
                && !text.contains('\\')
            {
                names.insert(OsString::from(text));
            }
        }
    }
    names
}

pub(super) fn is_entry_hidden(name: &OsStr, dot_hidden: &HashSet<OsString>) -> bool {
    name.as_encoded_bytes().starts_with(b".") || dot_hidden.contains(name)
}

#[cfg(test)]
mod tests;
