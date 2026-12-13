//! Standard Linux `vdir` (`vdirsyncer` / `khal`) filesystem storage with atomic persistence.
//!
//! Disk `vdir` is the sole source of truth (no EDS/Akonadi; CalDAV hrefs/ETags live outside `vdir`),
//! and updates preserve existing `.ics` filenames even when filename != `UID` (`vdirsyncer` hrefs).
//!
//! Layout:
//! ```text
//! <root>/
//!   <collection_slug>/
//!     displayname          # human-readable title
//!     color                # #RRGGBB
//!     description          # optional description
//!     order                # optional integer sort order
//!     readonly             # optional marker for read-only feeds/holidays
//!     <sanitized_uid>.ics  # one VCALENDAR resource per UID (master + overrides)
//! ```
use super::ics::{IcsDocument, IcsError};
use super::model::{
    CalendarCollection, CalendarColor, CalendarId, EventUid, PaletteRole, Rgb, SourceKind,
};
use super::store::{CalendarStore, ChangeSet, ResourceRef};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

/// Disk modification stamp (`mtime` nanoseconds since epoch + byte size) used for optimistic
/// concurrency detection against external `vdirsyncer` / `khal` writers (§4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileStamp {
    pub mtime_nanos: i128,
    pub size: u64,
}

impl FileStamp {
    fn from_path(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?;
        let mtime_nanos = match modified.duration_since(UNIX_EPOCH) {
            Ok(d) => i128::try_from(d.as_nanos()).unwrap_or(i128::MAX),
            Err(err) => -i128::try_from(err.duration().as_nanos()).unwrap_or(i128::MAX),
        };
        Some(Self {
            mtime_nanos,
            size: meta.len(),
        })
    }
}

/// Detected out-of-band filesystem change on a tracked vdir `.ics` resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalModification {
    pub resource: ResourceRef,
    pub path: PathBuf,
    pub expected: FileStamp,
    pub actual: Option<FileStamp>,
}

#[derive(Debug, thiserror::Error)]
pub enum VdirError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse {path}: {source}")]
    Ics {
        path: PathBuf,
        #[source]
        source: IcsError,
    },
    #[error("external modification detected at {} before save", .0.path.display())]
    ExternalModification(ExternalModification),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedOutcome {
    Seeded { collections: usize, files: usize },
    AlreadyPopulated,
}

#[derive(Debug)]
pub struct LoadedVdir {
    pub store: CalendarStore,
    pub warnings: Vec<String>,
}

/// Filesystem repository backing a [`CalendarStore`] with atomic `vdir` reads and writes.
#[derive(Debug)]
pub struct VdirRepository {
    root: PathBuf,
    /// Original on-disk path per `(calendar_id, uid)` so updates keep existing `vdirsyncer` filenames.
    paths: Mutex<HashMap<ResourceRef, PathBuf>>,
    /// Disk `(mtime_nanos, size)` stamp captured on load/persist for optimistic concurrency.
    stamps: Mutex<HashMap<ResourceRef, FileStamp>>,
}

impl VdirRepository {
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            paths: Mutex::new(HashMap::new()),
            stamps: Mutex::new(HashMap::new()),
        }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Seeds `self.root` from a bundled fixtures directory when the root does not exist or has
    /// no valid collection subdirectories yet.
    ///
    /// # Errors
    ///
    /// Fails on filesystem I/O errors while inspecting or copying the fixture tree.
    pub fn seed_from(&self, fixtures_dir: &Path) -> Result<SeedOutcome, VdirError> {
        if self.has_collections()? {
            return Ok(SeedOutcome::AlreadyPopulated);
        }
        fs::create_dir_all(&self.root).map_err(|source| VdirError::Io {
            path: self.root.clone(),
            source,
        })?;
        let mut collections = 0usize;
        let mut files = 0usize;
        let mut entries = sorted_dir_entries(fixtures_dir)?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let src_dir = entry.path();
            if !src_dir.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let Some(slug) = name.to_str() else {
                continue;
            };
            if CalendarId::from_str(slug).is_err() {
                continue;
            }
            let dst_dir = self.root.join(slug);
            fs::create_dir_all(&dst_dir).map_err(|source| VdirError::Io {
                path: dst_dir.clone(),
                source,
            })?;
            collections += 1;
            for file_entry in sorted_dir_entries(&src_dir)? {
                let src_file = file_entry.path();
                if !src_file.is_file() {
                    continue;
                }
                let data = fs::read(&src_file).map_err(|source| VdirError::Io {
                    path: src_file.clone(),
                    source,
                })?;
                let dst_file = dst_dir.join(file_entry.file_name());
                atomic_write(&dst_file, &data)?;
                files += 1;
            }
        }
        Ok(SeedOutcome::Seeded { collections, files })
    }

    /// Loads every collection and `.ics` file beneath `self.root`. Malformed individual `.ics`
    /// files are recorded in `warnings` instead of aborting the whole load.
    ///
    /// # Errors
    ///
    /// Fails if `self.root` cannot be read (a missing root yields an empty store).
    pub fn load(&self) -> Result<LoadedVdir, VdirError> {
        if !self.root.exists() {
            return Ok(LoadedVdir {
                store: CalendarStore::default(),
                warnings: Vec::new(),
            });
        }
        let mut ordered_collections: Vec<(i32, CalendarCollection)> = Vec::new();
        let mut events = Vec::new();
        let mut warnings = Vec::new();
        let mut path_map: HashMap<ResourceRef, PathBuf> = HashMap::new();
        let mut stamp_map: HashMap<ResourceRef, FileStamp> = HashMap::new();

        for (slot, entry) in sorted_dir_entries(&self.root)?.into_iter().enumerate() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let Some(slug) = entry.file_name().to_str().map(str::to_owned) else {
                warnings.push(format!("skipped non-UTF-8 directory {}", dir.display()));
                continue;
            };
            if slug.starts_with('.') {
                continue;
            }
            let Ok(id) = CalendarId::from_str(&slug) else {
                warnings.push(format!(
                    "skipped directory with invalid collection slug {slug:?}"
                ));
                continue;
            };
            let display_name = read_optional_trimmed(&dir.join("displayname"))?
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| slug.clone());
            let fallback_role = PaletteRole::ALL[slot % PaletteRole::ALL.len()];
            let color = read_optional_trimmed(&dir.join("color"))?
                .and_then(|raw| Rgb::from_str(&raw).ok())
                .map_or_else(|| CalendarColor::from(fallback_role), CalendarColor::from);
            let description = read_optional_trimmed(&dir.join("description"))?.unwrap_or_default();
            let order = read_optional_trimmed(&dir.join("order"))?
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(100);
            let read_only = dir.join("readonly").exists();
            let source = if read_only {
                SourceKind::ImportedIcs
            } else {
                SourceKind::LocalVdir
            };

            ordered_collections.push((
                order,
                CalendarCollection {
                    id: id.clone(),
                    display_name,
                    color,
                    visible: true,
                    read_only,
                    source,
                    description,
                },
            ));

            for file_entry in sorted_dir_entries(&dir)? {
                let path = file_entry.path();
                if !path.is_file()
                    || path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_none_or(|e| !e.eq_ignore_ascii_case("ics"))
                {
                    continue;
                }
                let bytes = match fs::read(&path) {
                    Ok(b) => b,
                    Err(e) => {
                        warnings.push(format!("failed to read {}: {e}", path.display()));
                        continue;
                    }
                };
                match IcsDocument::parse(&bytes, &id) {
                    Ok(doc) => {
                        for warn in doc.warnings {
                            warnings.push(format!("{}: {warn}", path.display()));
                        }
                        let disk_stamp = FileStamp::from_path(&path);
                        for event in doc.events {
                            let resource = ResourceRef {
                                calendar_id: id.clone(),
                                uid: event.uid.clone(),
                            };
                            path_map
                                .entry(resource.clone())
                                .or_insert_with(|| path.clone());
                            if let Some(stamp) = disk_stamp {
                                stamp_map.entry(resource).or_insert(stamp);
                            }
                            events.push(event);
                        }
                    }
                    Err(e) => warnings.push(format!("skipped {}: {e}", path.display())),
                }
            }
        }

        ordered_collections
            .sort_by(|(ord_a, col_a), (ord_b, col_b)| (ord_a, &col_a.id).cmp(&(ord_b, &col_b.id)));
        let collections = ordered_collections
            .into_iter()
            .map(|(_, col)| col)
            .collect();

        if let Ok(mut guard) = self.paths.lock() {
            *guard = path_map;
        }
        if let Ok(mut guard) = self.stamps.lock() {
            *guard = stamp_map;
        }
        Ok(LoadedVdir {
            store: CalendarStore::new(collections, events),
            warnings,
        })
    }

    /// Creates or updates a collection directory and its `displayname`, `color`, and `description` files.
    ///
    /// # Errors
    ///
    /// Fails on filesystem I/O errors.
    pub fn save_collection(&self, collection: &CalendarCollection) -> Result<(), VdirError> {
        let dir = self.collection_dir(&collection.id);
        fs::create_dir_all(&dir).map_err(|source| VdirError::Io {
            path: dir.clone(),
            source,
        })?;
        atomic_write(
            &dir.join("displayname"),
            format!("{}\n", collection.display_name).as_bytes(),
        )?;
        atomic_write(
            &dir.join("color"),
            format!("{}\n", collection.color.hex).as_bytes(),
        )?;
        let desc_path = dir.join("description");
        if collection.description.is_empty() {
            remove_if_exists(&desc_path)?;
        } else {
            atomic_write(
                &desc_path,
                format!("{}\n", collection.description).as_bytes(),
            )?;
        }
        Ok(())
    }

    /// Returns the last recorded disk stamp for `resource`, if tracked.
    #[must_use]
    pub fn file_stamp(&self, resource: &ResourceRef) -> Option<FileStamp> {
        self.stamps.lock().ok()?.get(resource).copied()
    }

    /// Returns `true` when `resource` has a tracked disk stamp that no longer matches disk
    /// (indicating an external `vdirsyncer` / `khal` write or removal since load/save).
    #[must_use]
    pub fn has_external_modification(&self, resource: &ResourceRef) -> bool {
        let Some(expected) = self.file_stamp(resource) else {
            return false;
        };
        let path = self
            .paths
            .lock()
            .ok()
            .and_then(|g| g.get(resource).cloned())
            .unwrap_or_else(|| self.default_path(resource));
        FileStamp::from_path(&path) != Some(expected)
    }

    /// Inspects every resource in `changes` for out-of-band disk changes before writing.
    #[must_use]
    pub fn detect_external_modifications(&self, changes: &ChangeSet) -> Vec<ExternalModification> {
        let mut conflicts = Vec::new();
        for resource in changes.upserts.iter().chain(&changes.removals) {
            let Some(expected) = self.file_stamp(resource) else {
                continue;
            };
            let path = self
                .paths
                .lock()
                .ok()
                .and_then(|g| g.get(resource).cloned())
                .unwrap_or_else(|| self.default_path(resource));
            let actual = FileStamp::from_path(&path);
            if actual != Some(expected) {
                conflicts.push(ExternalModification {
                    resource: resource.clone(),
                    path,
                    expected,
                    actual,
                });
            }
        }
        conflicts
    }

    /// Like [`Self::persist`], but refuses to overwrite or delete any file modified externally
    /// on disk since load/last save, returning [`VdirError::ExternalModification`].
    ///
    /// # Errors
    ///
    /// Fails with [`VdirError::ExternalModification`] on optimistic-concurrency mismatch or on I/O errors.
    pub fn persist_checked(
        &mut self,
        store: &CalendarStore,
        changes: &ChangeSet,
    ) -> Result<(), VdirError> {
        if let Some(conflict) = self
            .detect_external_modifications(changes)
            .into_iter()
            .next()
        {
            return Err(VdirError::ExternalModification(conflict));
        }
        self.persist(store, changes)
    }

    /// Atomically applies every upsert and removal in `changes` against `self.root`.
    ///
    /// # Errors
    ///
    /// Fails on filesystem I/O errors while writing or unlinking `.ics` files.
    pub fn persist(&mut self, store: &CalendarStore, changes: &ChangeSet) -> Result<(), VdirError> {
        for resource in &changes.removals {
            let path = self
                .remove_tracked_path(resource)
                .unwrap_or_else(|| self.default_path(resource));
            self.remove_tracked_stamp(resource);
            remove_if_exists(&path)?;
            if let Some(parent) = path.parent() {
                fsync_dir(parent);
            }
        }
        for resource in &changes.upserts {
            let Some(doc) = store.export_resource(&resource.uid) else {
                continue;
            };
            let dir = self.collection_dir(&resource.calendar_id);
            fs::create_dir_all(&dir).map_err(|source| VdirError::Io {
                path: dir.clone(),
                source,
            })?;
            let path = self.resolve_or_track_path(resource);
            atomic_write(&path, doc.to_ics().as_bytes())?;
            if let Some(stamp) = FileStamp::from_path(&path) {
                self.record_stamp(resource, stamp);
            }
        }
        Ok(())
    }

    /// Reads and parses an arbitrary external `.ics` file for import or preview.
    ///
    /// # Errors
    ///
    /// Fails on I/O errors or malformed iCalendar input.
    pub fn read_ics_file(
        &self,
        path: &Path,
        calendar_id: &CalendarId,
    ) -> Result<IcsDocument, VdirError> {
        let bytes = fs::read(path).map_err(|source| VdirError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        IcsDocument::parse(&bytes, calendar_id).map_err(|source| VdirError::Ics {
            path: path.to_path_buf(),
            source,
        })
    }

    /// Atomically exports an [`IcsDocument`] to `path`.
    ///
    /// # Errors
    ///
    /// Fails on filesystem I/O errors.
    pub fn write_ics_file(&self, path: &Path, doc: &IcsDocument) -> Result<(), VdirError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|source| VdirError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        atomic_write(path, doc.to_ics().as_bytes())
    }

    fn has_collections(&self) -> Result<bool, VdirError> {
        if !self.root.exists() {
            return Ok(false);
        }
        for entry in sorted_dir_entries(&self.root)? {
            if entry.path().is_dir()
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|s| CalendarId::from_str(s).is_ok())
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn collection_dir(&self, id: &CalendarId) -> PathBuf {
        self.root.join(id.as_str())
    }

    fn default_path(&self, resource: &ResourceRef) -> PathBuf {
        self.collection_dir(&resource.calendar_id)
            .join(format!("{}.ics", sanitize_uid_filename(&resource.uid)))
    }

    fn resolve_or_track_path(&self, resource: &ResourceRef) -> PathBuf {
        let Ok(mut guard) = self.paths.lock() else {
            return self.default_path(resource);
        };
        guard
            .entry(resource.clone())
            .or_insert_with(|| self.default_path(resource))
            .clone()
    }

    fn remove_tracked_path(&self, resource: &ResourceRef) -> Option<PathBuf> {
        self.paths.lock().ok()?.remove(resource)
    }

    fn record_stamp(&self, resource: &ResourceRef, stamp: FileStamp) {
        if let Ok(mut guard) = self.stamps.lock() {
            guard.insert(resource.clone(), stamp);
        }
    }

    fn remove_tracked_stamp(&self, resource: &ResourceRef) {
        if let Ok(mut guard) = self.stamps.lock() {
            guard.remove(resource);
        }
    }
}

/// Converts an arbitrary RFC 5545 `UID` into a safe, portable filename stem.
#[must_use]
pub fn sanitize_uid_filename(uid: &EventUid) -> String {
    let raw = uid.as_str();
    let mut clean: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    while clean.starts_with(['.', '-']) {
        clean.remove(0);
    }
    if clean.is_empty() || clean.len() > 160 || clean != raw {
        // Stable FNV-1a 64-bit suffix prevents collisions when characters are replaced or truncated.
        let hash = fnv1a_64(raw.as_bytes());
        let stem: String = clean.chars().take(120).collect();
        if stem.is_empty() {
            format!("event-{hash:016x}")
        } else if clean == raw && clean.len() <= 160 {
            clean
        } else {
            format!("{stem}-{hash:08x}")
        }
    } else {
        clean
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn sorted_dir_entries(dir: &Path) -> Result<Vec<fs::DirEntry>, VdirError> {
    let mut entries = Vec::new();
    let read = fs::read_dir(dir).map_err(|source| VdirError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    for item in read {
        let entry = item.map_err(|source| VdirError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        entries.push(entry);
    }
    entries.sort_by_key(fs::DirEntry::file_name);
    Ok(entries)
}

fn read_optional_trimmed(path: &Path) -> Result<Option<String>, VdirError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text.trim().to_owned())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(VdirError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn remove_if_exists(path: &Path) -> Result<(), VdirError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(VdirError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Writes `bytes` to `target` via a same-directory temporary file, `fsync`, atomic rename, and
/// parent-directory `fsync`.
fn atomic_write(target: &Path, bytes: &[u8]) -> Result<(), VdirError> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|source| VdirError::Io {
        path: parent.to_path_buf(),
        source,
    })?;
    tmp.write_all(bytes).map_err(|source| VdirError::Io {
        path: target.to_path_buf(),
        source,
    })?;
    tmp.as_file().sync_all().map_err(|source| VdirError::Io {
        path: target.to_path_buf(),
        source,
    })?;
    tmp.persist(target).map_err(|e| VdirError::Io {
        path: target.to_path_buf(),
        source: e.error,
    })?;
    fsync_dir(parent);
    Ok(())
}

fn fsync_dir(dir: &Path) {
    if let Ok(handle) = File::open(dir) {
        let _ = handle.sync_all();
    }
}
