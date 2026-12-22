//! Immutable virtual tree index of archive entries with O(1) directory lookups.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    time::SystemTime,
};

use super::{address::ArchivePath, error::Error, format::ArchiveFormat};

/// Default maximum number of entries indexed from a single archive.
pub const DEFAULT_MAX_INDEX_ENTRIES: usize = 500_000;

/// Default maximum directory nesting depth allowed during indexing.
pub const DEFAULT_MAX_INDEX_DEPTH: usize = 128;

/// Safety limits applied while constructing an [`ArchiveIndex`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexLimits {
    /// Maximum number of explicit entries accepted before returning [`Error::LimitExceeded`].
    pub max_entries: usize,
    /// Maximum inner path segment count accepted before returning [`Error::LimitExceeded`].
    pub max_depth: usize,
}

impl Default for IndexLimits {
    fn default() -> Self {
        Self {
            max_entries: DEFAULT_MAX_INDEX_ENTRIES,
            max_depth: DEFAULT_MAX_INDEX_DEPTH,
        }
    }
}

/// Kind of filesystem object represented by an archive entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryKind {
    Directory,
    File,
    SymbolicLink,
    Other,
}

/// Metadata for a single entry inside an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryMeta {
    pub name: String,
    pub inner_path: ArchivePath,
    pub kind: EntryKind,
    pub size: Option<u64>,
    pub compressed_size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub encrypted: bool,
    pub symlink_target: Option<String>,
    pub compression_method: Option<String>,
}

/// Cheap file identity snapshot used to validate cached [`ArchiveIndex`] entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileFingerprint {
    pub len: u64,
    pub modified: Option<SystemTime>,
    #[cfg(unix)]
    pub dev: u64,
    #[cfg(unix)]
    pub ino: u64,
}

impl FileFingerprint {
    /// Captures the fingerprint of `path` using filesystem metadata.
    ///
    /// # Errors
    /// Returns [`Error::Io`] if `metadata` fails for `path`.
    pub fn from_path(path: &Path) -> Result<Self, Error> {
        let meta = std::fs::metadata(path)?;
        Ok(Self::from_metadata(&meta))
    }

    /// Captures the fingerprint from already-fetched metadata.
    #[must_use]
    pub fn from_metadata(meta: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            Self {
                len: meta.len(),
                modified: meta.modified().ok(),
                dev: meta.dev(),
                ino: meta.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                len: meta.len(),
                modified: meta.modified().ok(),
            }
        }
    }
}

/// Immutable virtual directory tree representing the contents of an archive.
#[derive(Debug)]
pub struct ArchiveIndex {
    archive_path: PathBuf,
    format: ArchiveFormat,
    fingerprint: FileFingerprint,
    entries: BTreeMap<ArchivePath, EntryMeta>,
    children: HashMap<ArchivePath, Vec<ArchivePath>>,
    total_uncompressed_size: Option<u64>,
    encrypted: bool,
}

impl ArchiveIndex {
    /// Looks up all direct children of `dir` in O(1) map lookup time.
    ///
    /// Returns `None` if `dir` does not exist as a directory in the index.
    #[must_use]
    pub fn list_dir(&self, dir: &ArchivePath) -> Option<Vec<EntryMeta>> {
        let child_paths = self.children.get(dir)?;
        let mut items: Vec<EntryMeta> = child_paths
            .iter()
            .filter_map(|p| self.entries.get(p).cloned())
            .collect();
        items.sort_by(|a, b| {
            let a_dir = a.kind == EntryKind::Directory;
            let b_dir = b.kind == EntryKind::Directory;
            b_dir.cmp(&a_dir).then_with(|| a.name.cmp(&b.name))
        });
        Some(items)
    }

    /// Returns metadata for a single entry if present.
    #[must_use]
    pub fn entry(&self, path: &ArchivePath) -> Option<&EntryMeta> {
        self.entries.get(path)
    }

    /// Returns all direct children of the archive root.
    #[must_use]
    pub fn top_level_entries(&self) -> Vec<EntryMeta> {
        self.list_dir(&ArchivePath::root()).unwrap_or_default()
    }

    /// Returns every entry strictly underneath `dir` in deterministic path order.
    #[must_use]
    pub fn all_entries_under(&self, dir: &ArchivePath) -> Vec<EntryMeta> {
        self.entries
            .values()
            .filter(|meta| meta.inner_path.is_descendant_of(dir))
            .cloned()
            .collect()
    }

    /// Returns the total number of indexed entries (including synthesized parent directories).
    #[must_use]
    pub fn total_entries(&self) -> usize {
        self.entries.len()
    }

    /// Returns the sum of uncompressed file sizes when known for every file entry.
    #[must_use]
    pub fn total_uncompressed_size(&self) -> Option<u64> {
        self.total_uncompressed_size
    }

    /// Returns `true` if any entry or archive header is encrypted.
    #[must_use]
    pub fn is_encrypted(&self) -> bool {
        self.encrypted
    }

    /// Returns the local path to the indexed archive file.
    #[must_use]
    pub fn archive_path(&self) -> &Path {
        &self.archive_path
    }

    /// Returns the detected format of the archive.
    #[must_use]
    pub fn format(&self) -> ArchiveFormat {
        self.format
    }

    /// Returns the file fingerprint recorded when the index was built.
    #[must_use]
    pub fn fingerprint(&self) -> FileFingerprint {
        self.fingerprint
    }
}

/// Accumulates entries, synthesizes implicit parent directories, and enforces
/// safety limits before sealing an immutable [`ArchiveIndex`].
pub(crate) struct IndexBuilder {
    archive_path: PathBuf,
    format: ArchiveFormat,
    fingerprint: FileFingerprint,
    limits: IndexLimits,
    explicit_count: usize,
    entries: BTreeMap<ArchivePath, EntryMeta>,
    encrypted: bool,
}

impl IndexBuilder {
    pub(crate) fn new(
        archive_path: PathBuf,
        format: ArchiveFormat,
        fingerprint: FileFingerprint,
        limits: IndexLimits,
    ) -> Self {
        Self {
            archive_path,
            format,
            fingerprint,
            limits,
            explicit_count: 0,
            entries: BTreeMap::new(),
            encrypted: false,
        }
    }

    pub(crate) fn mark_encrypted(&mut self) {
        self.encrypted = true;
    }

    pub(crate) fn push(&mut self, meta: EntryMeta) -> Result<(), Error> {
        if meta.inner_path.is_root() {
            return Ok(());
        }
        self.explicit_count += 1;
        if self.explicit_count > self.limits.max_entries {
            return Err(Error::LimitExceeded(format!(
                "archive exceeds {} entries",
                self.limits.max_entries
            )));
        }
        if meta.inner_path.depth() > self.limits.max_depth {
            return Err(Error::LimitExceeded(format!(
                "entry depth exceeds {}: {}",
                self.limits.max_depth, meta.inner_path
            )));
        }
        if meta.encrypted {
            self.encrypted = true;
        }
        self.ensure_ancestors(&meta.inner_path);
        // Deterministic duplicate handling: later explicit entry replaces earlier
        // entry, except a non-directory never replaces an existing directory.
        if let Some(existing) = self.entries.get(&meta.inner_path)
            && existing.kind == EntryKind::Directory
            && meta.kind != EntryKind::Directory
        {
            return Ok(());
        }
        self.entries.insert(meta.inner_path.clone(), meta);
        Ok(())
    }

    fn ensure_ancestors(&mut self, path: &ArchivePath) {
        let mut cursor = path.parent();
        while let Some(parent) = cursor {
            if parent.is_root() {
                break;
            }
            if self.entries.contains_key(&parent) {
                break;
            }
            let name = parent.file_name().unwrap_or_default().to_owned();
            self.entries.insert(
                parent.clone(),
                EntryMeta {
                    name,
                    inner_path: parent.clone(),
                    kind: EntryKind::Directory,
                    size: None,
                    compressed_size: None,
                    modified: None,
                    encrypted: false,
                    symlink_target: None,
                    compression_method: None,
                },
            );
            cursor = parent.parent();
        }
    }

    pub(crate) fn finish(self) -> ArchiveIndex {
        let mut children: HashMap<ArchivePath, Vec<ArchivePath>> = HashMap::new();
        children.insert(ArchivePath::root(), Vec::new());

        let mut total_size: Option<u64> = Some(0);
        for (path, meta) in &self.entries {
            if meta.kind == EntryKind::Directory {
                children.entry(path.clone()).or_default();
            }
            let parent = path.parent().unwrap_or_else(ArchivePath::root);
            children.entry(parent).or_default().push(path.clone());

            if meta.kind == EntryKind::File {
                total_size = match (total_size, meta.size) {
                    (Some(sum), Some(sz)) => sum.checked_add(sz),
                    _ => None,
                };
            }
        }

        ArchiveIndex {
            archive_path: self.archive_path,
            format: self.format,
            fingerprint: self.fingerprint,
            entries: self.entries,
            children,
            total_uncompressed_size: total_size,
            encrypted: self.encrypted,
        }
    }
}
