//! File change sources shared by desktop adapters and application preferences.

mod hub;

pub use hub::{WatchHub, WatchRequest, WatchSubscription, shared_hub};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use tokio::sync::mpsc::Sender;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DirectoryIdentity {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

impl DirectoryIdentity {
    fn of(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        if !metadata.is_dir() {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            Some(Self {
                device: metadata.dev(),
                inode: metadata.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            Some(Self {})
        }
    }
}

// Resolve the existing prefix even when the watched file has not been created.
// This makes parent-link retargeting visible in the cached target identity too.
fn resolved_target(path: &Path) -> Option<PathBuf> {
    path.ancestors().find_map(|ancestor| {
        let resolved = std::fs::canonicalize(ancestor).ok()?;
        Some(resolved.join(path.strip_prefix(ancestor).ok()?))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WatchMode {
    Files,
    Directories,
}

pub struct Sources {
    requested: Vec<PathBuf>,
    mode: WatchMode,
    active_mode: Option<WatchMode>,
    targets: Vec<PathBuf>,
    directories: BTreeMap<PathBuf, DirectoryIdentity>,
    sender: Sender<()>,
    subscription: Option<WatchSubscription>,
}

impl Sources {
    pub fn new(sender: Sender<()>) -> Self {
        Self {
            requested: Vec::new(),
            mode: WatchMode::Files,
            active_mode: None,
            targets: Vec::new(),
            directories: BTreeMap::new(),
            sender,
            subscription: None,
        }
    }

    /// Watch parents so atomic replacement, missing files and managed symlinks are followed.
    ///
    /// # Errors
    /// Reports unavailable platform watches; the previous valid watcher is retained.
    pub fn set_paths(&mut self, paths: Vec<PathBuf>) -> notify::Result<()> {
        self.mode = WatchMode::Files;
        self.requested = paths;
        self.refresh()
    }

    /// Watch directories and their existing ancestors so child changes inside each directory
    /// as well as creation or replacement of missing directories trigger reloads.
    ///
    /// # Errors
    /// Reports unavailable platform watches; the previous valid watcher is retained.
    pub fn set_directories(&mut self, paths: Vec<PathBuf>) -> notify::Result<()> {
        self.mode = WatchMode::Directories;
        self.requested = paths;
        self.refresh()
    }

    /// Follow directories and symlink targets that were created or replaced after startup.
    ///
    /// # Errors
    /// Reports unavailable platform watches, retaining the previous watcher.
    pub fn refresh(&mut self) -> notify::Result<()> {
        self.refresh_with(|watcher, path| watcher.watch(path, RecursiveMode::NonRecursive))
    }

    fn refresh_with(
        &mut self,
        mut watch: impl FnMut(&mut RecommendedWatcher, &Path) -> notify::Result<()>,
    ) -> notify::Result<()> {
        let targets: BTreeSet<_> = self
            .requested
            .iter()
            .flat_map(|path| std::iter::once(path.clone()).chain(resolved_target(path)))
            .collect();
        let mut essential = BTreeSet::new();
        let mut directories = BTreeMap::new();
        let skip = match self.mode {
            WatchMode::Files => 1,
            WatchMode::Directories => 0,
        };
        for target in &targets {
            // A watch on a symlinked directory follows its current inode. Also
            // watch the ancestors and record directory identities so replacing
            // a real directory at the same path rebinds the platform watch.
            let mut has_leaf_parent = false;
            for ancestor in target.ancestors().skip(skip) {
                let Some(identity) = DirectoryIdentity::of(ancestor) else {
                    continue;
                };
                let directory = ancestor.to_path_buf();
                if !has_leaf_parent {
                    has_leaf_parent = true;
                    essential.insert(directory.clone());
                }
                directories.insert(directory, identity);
            }
        }
        let targets: Vec<_> = targets.into_iter().collect();
        if targets == self.targets
            && directories == self.directories
            && self.active_mode == Some(self.mode)
        {
            return Ok(());
        }
        if directories.is_empty() {
            self.targets = targets;
            self.active_mode = Some(self.mode);
            self.directories.clear();
            self.subscription = None;
            return Ok(());
        }
        let filter = targets.clone();
        let mode = self.mode;
        let sender = self.sender.clone();
        let mut subscription = shared_hub().subscribe(
            move |event: Result<&notify::Event, &notify::Error>| match event {
                Ok(event)
                    if matches!(
                        event.kind,
                        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
                    ) && event.paths.iter().any(|path| {
                        filter.iter().any(|target| match mode {
                            WatchMode::Files => path == target || target.starts_with(path),
                            WatchMode::Directories => {
                                path == target
                                    || target.starts_with(path)
                                    || path.starts_with(target)
                            }
                        })
                    }) =>
                {
                    let _ = sender.try_send(());
                }
                Err(error) => tracing::warn!(%error, "desktop file watcher error"),
                _ => {}
            },
        );
        let requests: Vec<WatchRequest> = directories
            .keys()
            .map(|directory| WatchRequest {
                path: directory.clone(),
                mode: RecursiveMode::NonRecursive,
                required: essential.contains(directory),
            })
            .collect();
        let active_paths = subscription
            .replace_watches_with(requests, |watcher, path, _mode| watch(watcher, path))?;
        let active_set: BTreeSet<PathBuf> = active_paths.into_iter().collect();
        let active_directories = directories
            .into_iter()
            .filter(|(directory, _)| active_set.contains(directory))
            .collect();
        self.targets = targets;
        self.active_mode = Some(self.mode);
        self.directories = active_directories;
        self.subscription = Some(subscription);
        Ok(())
    }
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests;
