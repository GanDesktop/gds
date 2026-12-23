//! FreeDesktop Desktop Bookmark Specification 1.0 (`$XDG_DATA_HOME/recently-used.xbel`).
//!
//! Recording a file keeps the 1,000 most recent bookmarks across all applications. Retained
//! bookmarks keep their third-party application metadata, groups and private flags.

mod xml;

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, LazyLock, Mutex, Weak},
    time::{Duration, Instant, SystemTime},
};

use chrono::{DateTime, SecondsFormat, Utc};
use roxmltree::{Document, Node};

use super::file_uri::{encode_local_file_uri, local_hostname, parse_local_file_uri_with_host};
use crate::persistence::lock_file::{self, LockError};
#[cfg(test)]
use xml::escape_xml_attr;
use xml::{
    DocumentEnvelope, bookmark_mime_type, build_new_bookmark, is_private_bookmark, render_xbel,
    update_existing_bookmark,
};

const BOOKMARK_NS: &str = "http://www.freedesktop.org/standards/desktop-bookmarks";
const MIME_NS: &str = "http://www.freedesktop.org/standards/shared-mime-info";
const FREEDESKTOP_OWNER: &str = "http://freedesktop.org";
const MAX_XBEL_BYTES: u64 = 16 * 1024 * 1024;
// Use the same shared-history capacity as GTK's GtkRecentManager.
const MAX_BOOKMARKS: usize = 1_000;
const LOCK_RETRY_BUDGET: Duration = Duration::from_secs(1);
const LOCK_RETRY_INTERVAL: Duration = Duration::from_millis(2);

static PATH_WRITE_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Weak<PathLock>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// One visible local-file entry parsed from `recently-used.xbel`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentEntry {
    pub path: PathBuf,
    pub uri: String,
    pub mime_type: Option<String>,
    pub added: Option<SystemTime>,
    pub modified: Option<SystemTime>,
    pub visited: Option<SystemTime>,
}

impl RecentEntry {
    /// Most recent timestamp among `visited`, `modified`, and `added`.
    #[must_use]
    pub fn latest_timestamp(&self) -> Option<SystemTime> {
        [self.visited, self.modified, self.added]
            .into_iter()
            .flatten()
            .max()
    }
}

/// Resolve `$XDG_DATA_HOME/recently-used.xbel` (falling back to `~/.local/share/recently-used.xbel`).
#[must_use]
pub fn default_path() -> Option<PathBuf> {
    crate::service::xdg::data_dirs_with_origin()
        .into_iter()
        .find_map(|(dir, is_user)| is_user.then(|| dir.join("recently-used.xbel")))
}

/// List visible local recent files from the user's default `recently-used.xbel`, newest first.
///
/// # Errors
/// Reports unreadable or malformed XBEL files (missing files return an empty list).
pub fn list_default() -> io::Result<Vec<RecentEntry>> {
    let Some(path) = default_path() else {
        return Ok(Vec::new());
    };
    read_from(&path)
}

/// Record a local file access into the user's default `recently-used.xbel`.
///
/// # Errors
/// Rejects non-absolute paths and reports XML or filesystem errors.
pub fn record_default(
    file_path: &Path,
    mime_type: Option<&str>,
    app_name: &str,
    exec: &str,
) -> io::Result<()> {
    let Some(xbel_path) = default_path() else {
        return Ok(());
    };
    record_at(&xbel_path, file_path, mime_type, app_name, exec)
}

/// Remove a local file entry from the user's default `recently-used.xbel`.
///
/// # Errors
/// Reports XML or filesystem errors.
pub fn remove_default(file_path: &Path) -> io::Result<()> {
    let Some(xbel_path) = default_path() else {
        return Ok(());
    };
    remove_at(&xbel_path, file_path)
}

/// Clear all entries in the user's default `recently-used.xbel`.
///
/// # Errors
/// Reports filesystem errors writing the cleared XBEL document.
pub fn clear_default() -> io::Result<()> {
    let Some(xbel_path) = default_path() else {
        return Ok(());
    };
    clear_at(&xbel_path)
}

/// Parse visible local-file entries from `xbel_path`, sorted newest-first and deduplicated by path.
///
/// # Errors
/// Reports I/O failures (other than `NotFound`), oversized files, or malformed XML.
pub fn read_from(xbel_path: &Path) -> io::Result<Vec<RecentEntry>> {
    let Some(xml) = read_xbel_string(xbel_path)? else {
        return Ok(Vec::new());
    };
    parse_entries(&xml, local_hostname().as_deref())
}

fn read_xbel_string(xbel_path: &Path) -> io::Result<Option<String>> {
    match crate::persistence::regular_file::read_to_string_bounded(
        xbel_path,
        MAX_XBEL_BYTES,
        crate::persistence::regular_file::SymlinkPolicy::Follow,
    ) {
        Ok(read) => Ok(Some(read.contents)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

struct ParsedXbel<'a> {
    doc: Document<'a>,
}

impl<'a> ParsedXbel<'a> {
    fn parse(xml: &'a str) -> io::Result<Self> {
        let doc = Document::parse(xml)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if doc.root_element().tag_name().name() != "xbel" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected <xbel> root element",
            ));
        }
        Ok(Self { doc })
    }

    fn root(&self) -> Node<'_, 'a> {
        self.doc.root_element()
    }
}

fn parse_entries(xml: &str, hostname: Option<&str>) -> io::Result<Vec<RecentEntry>> {
    let parsed = ParsedXbel::parse(xml)?;
    let root = parsed.root();

    let mut entries = Vec::new();
    for node in root
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == "bookmark")
    {
        let Some(href) = node.attribute("href") else {
            continue;
        };
        if is_private_bookmark(node) {
            continue;
        }
        let Some(path) = parse_local_file_uri_with_host(href, hostname) else {
            continue;
        };
        let added = node.attribute("added").and_then(parse_timestamp);
        let modified = node.attribute("modified").and_then(parse_timestamp);
        let visited = node.attribute("visited").and_then(parse_timestamp);
        let mime_type = bookmark_mime_type(node).map(str::to_owned);
        entries.push(RecentEntry {
            path,
            uri: href.to_owned(),
            mime_type,
            added,
            modified,
            visited,
        });
    }

    entries.sort_by_key(|entry| std::cmp::Reverse(entry.latest_timestamp()));
    let mut seen = HashSet::with_capacity(entries.len());
    entries.retain(|entry| seen.insert(entry.path.clone()));
    Ok(entries)
}

/// Record or update `file_path` in `xbel_path`. When the shared history exceeds 1,000 entries,
/// evict the oldest by the latest of their visited, modified and added timestamps.
/// Other retained bookmarks keep their original XML.
///
/// # Errors
/// Rejects non-absolute paths and reports XML or filesystem failures.
pub fn record_at(
    xbel_path: &Path,
    file_path: &Path,
    mime_type: Option<&str>,
    app_name: &str,
    exec: &str,
) -> io::Result<()> {
    if !file_path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "recent file path must be absolute",
        ));
    }
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true);
    record_at_timestamp(xbel_path, file_path, mime_type, app_name, exec, &now)
}

fn record_at_timestamp(
    xbel_path: &Path,
    file_path: &Path,
    mime_type: Option<&str>,
    app_name: &str,
    exec: &str,
    timestamp: &str,
) -> io::Result<()> {
    let parent = xbel_parent(xbel_path)?;
    fs::create_dir_all(parent)?;
    let _guard = acquire_write_lock(xbel_path)?;

    let target_uri = encode_local_file_uri(file_path);
    let mime = mime_type
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("application/octet-stream");

    let existing_xml = read_xbel_string(xbel_path)?;
    let mut envelope = DocumentEnvelope::default();
    let mut bookmarks: Vec<(Option<SystemTime>, String)> = Vec::new();
    let mut updated_existing = None;

    if let Some(ref xml) = existing_xml {
        let parsed = ParsedXbel::parse(xml)?;
        let root = parsed.root();
        envelope = DocumentEnvelope::from_root(xml, root);
        let hostname = local_hostname();
        for node in root
            .children()
            .filter(|child| child.is_element() && child.tag_name().name() == "bookmark")
        {
            let raw = &xml[node.range()];
            let is_match = node.attribute("href").is_some_and(|href| {
                href == target_uri
                    || parse_local_file_uri_with_host(href, hostname.as_deref()).as_deref()
                        == Some(file_path)
            });
            if is_match && updated_existing.is_none() {
                updated_existing = Some(update_existing_bookmark(
                    xml, node, &envelope, mime, app_name, exec, timestamp,
                )?);
            } else if !is_match {
                let ts = [
                    node.attribute("visited"),
                    node.attribute("modified"),
                    node.attribute("added"),
                ]
                .into_iter()
                .flatten()
                .filter_map(parse_timestamp)
                .max();
                bookmarks.push((ts, raw.to_owned()));
            }
        }
    }

    let entry_xml = match updated_existing {
        Some(updated) => updated,
        None => build_new_bookmark(&envelope, &target_uri, mime, app_name, exec, timestamp)?,
    };
    let entry_ts = parse_timestamp(timestamp);
    bookmarks.push((entry_ts, entry_xml));

    if bookmarks.len() > MAX_BOOKMARKS {
        // Keep the newest MAX_BOOKMARKS entries while preserving relative order among survivors.
        let mut order: Vec<usize> = (0..bookmarks.len()).collect();
        order.sort_by(|&a, &b| bookmarks[b].0.cmp(&bookmarks[a].0));
        let keep: HashSet<usize> = order.into_iter().take(MAX_BOOKMARKS).collect();
        bookmarks = bookmarks
            .into_iter()
            .enumerate()
            .filter_map(|(idx, item)| keep.contains(&idx).then_some(item))
            .collect();
    }

    let kept_raw: Vec<String> = bookmarks.into_iter().map(|(_, raw)| raw).collect();
    let out = render_xbel(&envelope, &kept_raw)?;
    atomic_write_xbel(xbel_path, out.as_bytes())
}

fn retain_bookmarks(
    xbel_path: &Path,
    mut should_remove: impl FnMut(Node<'_, '_>, Option<&str>) -> bool,
) -> io::Result<()> {
    let parent = xbel_parent(xbel_path)?;
    if !parent.exists() {
        return Ok(());
    }
    let _guard = acquire_write_lock(xbel_path)?;

    let Some(xml) = read_xbel_string(xbel_path)? else {
        return Ok(());
    };
    let parsed = ParsedXbel::parse(&xml)?;
    let root = parsed.root();

    let envelope = DocumentEnvelope::from_root(&xml, root);
    let hostname = local_hostname();
    let mut kept = Vec::new();
    let mut removed = false;
    for node in root
        .children()
        .filter(|child| child.is_element() && child.tag_name().name() == "bookmark")
    {
        if should_remove(node, hostname.as_deref()) {
            removed = true;
        } else {
            kept.push(xml[node.range()].trim().to_owned());
        }
    }
    if !removed {
        return Ok(());
    }

    let out = render_xbel(&envelope, &kept)?;
    atomic_write_xbel(xbel_path, out.as_bytes())
}

/// Remove any local-file bookmark matching `file_path` from `xbel_path`, preserving all other
/// entries, foreign XML namespaces, and non-bookmark nodes verbatim.
///
/// # Errors
/// Reports XML or filesystem failures.
pub fn remove_at(xbel_path: &Path, file_path: &Path) -> io::Result<()> {
    retain_bookmarks(xbel_path, |node, hostname| {
        node.attribute("href")
            .and_then(|uri| parse_local_file_uri_with_host(uri, hostname))
            .as_deref()
            == Some(file_path)
    })
}

/// Clear visible local-file entries in `xbel_path`, preserving `<bookmark:private/>`, non-`file://`
/// bookmarks, foreign namespaces, and non-bookmark nodes (`0o600`).
///
/// # Errors
/// Reports filesystem errors.
pub fn clear_at(xbel_path: &Path) -> io::Result<()> {
    retain_bookmarks(xbel_path, |node, hostname| {
        !is_private_bookmark(node)
            && node
                .attribute("href")
                .and_then(|uri| parse_local_file_uri_with_host(uri, hostname))
                .is_some()
    })
}

struct PathLock {
    held: Mutex<bool>,
    ready: Condvar,
}

impl PathLock {
    fn new() -> Self {
        Self {
            held: Mutex::new(false),
            ready: Condvar::new(),
        }
    }

    fn acquire(self: Arc<Self>, deadline: Instant) -> io::Result<PathLockGuard> {
        let mut held = self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *held {
            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "timed out waiting for in-process recently-used.xbel write lock",
                ));
            }
            let (guard, wait_result) = self
                .ready
                .wait_timeout(held, deadline.saturating_duration_since(now))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            held = guard;
            if wait_result.timed_out() && *held {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "timed out waiting for in-process recently-used.xbel write lock",
                ));
            }
        }
        *held = true;
        drop(held);
        Ok(PathLockGuard { lock: self })
    }
}

struct PathLockGuard {
    lock: Arc<PathLock>,
}

impl Drop for PathLockGuard {
    fn drop(&mut self) {
        let mut held = self
            .lock
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *held = false;
        drop(held);
        self.lock.ready.notify_one();
    }
}

fn lock_key(lock_path: &Path) -> PathBuf {
    if let (Some(parent), Some(file_name)) = (lock_path.parent(), lock_path.file_name())
        && let Ok(canonical_parent) = fs::canonicalize(parent)
    {
        return canonical_parent.join(file_name);
    }
    lock_path.to_path_buf()
}

fn path_write_lock(lock_path: &Path) -> Arc<PathLock> {
    let key = lock_key(lock_path);
    let mut locks = PATH_WRITE_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    locks.retain(|_, weak| weak.strong_count() > 0);
    if let Some(existing) = locks.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let lock = Arc::new(PathLock::new());
    locks.insert(key, Arc::downgrade(&lock));
    lock
}

struct WriteLockGuard {
    // Release the OS `flock` before waking the next in-process waiter for this path.
    _file: fs::File,
    _path_lock: PathLockGuard,
}

fn xbel_parent(xbel_path: &Path) -> io::Result<&Path> {
    xbel_path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "recently-used.xbel path has no parent directory",
        )
    })
}

fn lock_file_path(xbel_path: &Path) -> PathBuf {
    lock_file::sidecar_path(xbel_path)
}

fn open_lock_file(path: &Path) -> io::Result<fs::File> {
    lock_file::open(path)
}

fn acquire_write_lock(xbel_path: &Path) -> io::Result<WriteLockGuard> {
    acquire_write_lock_with_budget(xbel_path, LOCK_RETRY_BUDGET)
}

fn acquire_write_lock_with_budget(
    xbel_path: &Path,
    budget: Duration,
) -> io::Result<WriteLockGuard> {
    let deadline = Instant::now() + budget;
    let lock_path = lock_file_path(xbel_path);
    let path_lock = path_write_lock(&lock_path).acquire(deadline)?;
    let file = open_lock_file(&lock_path)?;
    lock_file::acquire_until(&file, deadline, LOCK_RETRY_INTERVAL, || false).map_err(|error| {
        match error {
            LockError::TimedOut | LockError::Cancelled => io::Error::new(
                io::ErrorKind::WouldBlock,
                "timed out waiting for recently-used.xbel write lock",
            ),
            LockError::Io(error) => error,
        }
    })?;
    Ok(WriteLockGuard {
        _file: file,
        _path_lock: path_lock,
    })
}

fn atomic_write_xbel(xbel_path: &Path, content: &[u8]) -> io::Result<()> {
    use std::io::Write as _;

    let parent = xbel_parent(xbel_path)?;
    fs::create_dir_all(parent)?;

    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    temp.write_all(content)?;
    temp.as_file().sync_data()?;
    temp.persist(xbel_path).map_err(|error| error.error)?;
    Ok(())
}

fn parse_timestamp(raw: &str) -> Option<SystemTime> {
    DateTime::parse_from_rfc3339(raw).ok().map(SystemTime::from)
}

#[cfg(test)]
mod tests;
