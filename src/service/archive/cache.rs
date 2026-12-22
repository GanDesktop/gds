//! Bounded LRU index cache validated by file fingerprint, plus session passwords.

use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use tokio_util::sync::CancellationToken;

use super::{
    error::Error,
    index::{ArchiveIndex, FileFingerprint, IndexLimits},
    read::index_archive_with_limits,
};

/// Default maximum number of archive indexes retained in memory.
pub const DEFAULT_CACHE_CAPACITY: usize = 32;

struct CacheState {
    capacity: usize,
    entries: HashMap<PathBuf, Arc<ArchiveIndex>>,
    order: VecDeque<PathBuf>,
    passwords: HashMap<PathBuf, String>,
}

impl CacheState {
    fn touch(&mut self, path: &Path) {
        if let Some(pos) = self.order.iter().position(|p| p == path) {
            self.order.remove(pos);
        }
        self.order.push_back(path.to_path_buf());
    }

    fn insert(&mut self, path: PathBuf, index: Arc<ArchiveIndex>) {
        if self.capacity == 0 {
            return;
        }
        self.touch(&path);
        self.entries.insert(path, index);
        while self.order.len() > self.capacity {
            if let Some(evicted) = self.order.pop_front() {
                self.entries.remove(&evicted);
            }
        }
    }

    fn remove(&mut self, path: &Path) {
        self.entries.remove(path);
        if let Some(pos) = self.order.iter().position(|p| p == path) {
            self.order.remove(pos);
        }
    }
}

/// Shareable handle to a bounded LRU [`ArchiveIndex`] cache and in-memory
/// session password store.
///
/// Uses a short synchronous [`std::sync::Mutex`] strictly dropped before any I/O.
#[derive(Clone)]
pub struct ArchiveCache {
    state: Arc<Mutex<CacheState>>,
}

impl Default for ArchiveCache {
    fn default() -> Self {
        Self::new(DEFAULT_CACHE_CAPACITY)
    }
}

impl ArchiveCache {
    /// Creates a new cache retaining up to `capacity` parsed indexes.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            state: Arc::new(Mutex::new(CacheState {
                capacity,
                entries: HashMap::new(),
                order: VecDeque::new(),
                passwords: HashMap::new(),
            })),
        }
    }

    /// Returns a cached [`ArchiveIndex`] if its [`FileFingerprint`] still matches
    /// the file on disk, otherwise re-indexes and caches the fresh result.
    ///
    /// # Errors
    /// Returns an error if the archive cannot be inspected, fails to parse,
    /// requires a password, exceeds limits, or `cancel` is triggered.
    pub fn open_index(
        &self,
        path: &Path,
        password: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<Arc<ArchiveIndex>, Error> {
        self.open_index_with_limits(path, password, IndexLimits::default(), cancel)
    }

    /// Like [`Self::open_index`], using custom [`IndexLimits`] when indexing.
    ///
    /// # Errors
    /// Returns an error if the archive cannot be inspected, fails to parse,
    /// requires a password, exceeds `limits`, or `cancel` is triggered.
    pub fn open_index_with_limits(
        &self,
        path: &Path,
        password: Option<&str>,
        limits: IndexLimits,
        cancel: &CancellationToken,
    ) -> Result<Arc<ArchiveIndex>, Error> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let fingerprint = FileFingerprint::from_path(path)?;

        let cached_password = {
            let mut guard = self.lock();
            if let Some(existing) = guard.entries.get(path).cloned() {
                if existing.fingerprint() == fingerprint {
                    guard.touch(path);
                    return Ok(existing);
                }
                guard.remove(path);
            }
            guard.passwords.get(path).cloned()
        };

        let effective_password = password.or(cached_password.as_deref());
        let index = Arc::new(index_archive_with_limits(
            path,
            effective_password,
            limits,
            cancel,
        )?);

        let mut guard = self.lock();
        guard.insert(path.to_path_buf(), Arc::clone(&index));
        Ok(index)
    }

    /// Stores a session-only password in memory for `path`.
    pub fn set_password(&self, path: impl Into<PathBuf>, password: impl Into<String>) {
        self.lock().passwords.insert(path.into(), password.into());
    }

    /// Returns the stored session password for `path`, if any.
    #[must_use]
    pub fn password(&self, path: &Path) -> Option<String> {
        self.lock().passwords.get(path).cloned()
    }

    /// Removes the stored session password for `path`.
    pub fn clear_password(&self, path: &Path) {
        self.lock().passwords.remove(path);
    }

    /// Clears all stored session passwords from memory.
    pub fn clear_all_passwords(&self) {
        self.lock().passwords.clear();
    }

    /// Evicts any cached index for `path`.
    pub fn invalidate(&self, path: &Path) {
        self.lock().remove(path);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CacheState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
