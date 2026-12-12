//! Portable filesystem path fingerprint for cache invalidation.

use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "appearance", derive(serde::Deserialize, serde::Serialize))]
#[cfg_attr(feature = "appearance", serde(tag = "kind", rename_all = "snake_case"))]
enum PathState {
    Missing,
    Present {
        is_dir: bool,
        link_target: Option<PathBuf>,
        len: u64,
        mtime_sec: i64,
        mtime_nsec: u32,
        #[cfg(unix)]
        device: u64,
        #[cfg(unix)]
        inode: u64,
        #[cfg(unix)]
        ctime_sec: i64,
        #[cfg(unix)]
        ctime_nsec: u32,
    },
}

/// Snapshot of a filesystem path's metadata (or absence) used to detect external changes.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "appearance", derive(serde::Deserialize, serde::Serialize))]
pub struct PathStamp {
    path: PathBuf,
    state: PathState,
}

impl PathStamp {
    /// Capture the current metadata state of `path`.
    #[must_use]
    pub fn capture(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            state: capture_state(path),
        }
    }

    /// Capture metadata stamps for every path in `paths`.
    #[must_use]
    pub fn capture_all(paths: &[PathBuf]) -> Vec<Self> {
        paths.iter().map(|path| Self::capture(path)).collect()
    }

    /// Returns `true` when `path` currently matches the captured state.
    #[must_use]
    pub fn is_unchanged(&self) -> bool {
        capture_state(&self.path) == self.state
    }

    /// Returns `true` when every recorded stamp still matches the filesystem.
    #[must_use]
    pub fn all_unchanged(stamps: &[Self]) -> bool {
        stamps.iter().all(Self::is_unchanged)
    }
}

fn capture_state(path: &Path) -> PathState {
    let Ok(link_meta) = fs::symlink_metadata(path) else {
        return PathState::Missing;
    };
    let link_target = link_meta
        .file_type()
        .is_symlink()
        .then(|| fs::read_link(path).ok())
        .flatten();
    let meta = fs::metadata(path).unwrap_or(link_meta);

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        PathState::Present {
            is_dir: meta.is_dir(),
            link_target,
            len: meta.len(),
            mtime_sec: meta.mtime(),
            mtime_nsec: u32::try_from(meta.mtime_nsec()).unwrap_or(0),
            device: meta.dev(),
            inode: meta.ino(),
            ctime_sec: meta.ctime(),
            ctime_nsec: u32::try_from(meta.ctime_nsec()).unwrap_or(0),
        }
    }

    #[cfg(not(unix))]
    {
        let (mtime_sec, mtime_nsec) =
            meta.modified().ok().map_or((0, 0), |modified| {
                match modified.duration_since(std::time::UNIX_EPOCH) {
                    Ok(duration) => (
                        i64::try_from(duration.as_secs()).unwrap_or(i64::MAX),
                        duration.subsec_nanos(),
                    ),
                    Err(error) => {
                        let duration = error.duration();
                        (
                            -i64::try_from(duration.as_secs()).unwrap_or(i64::MAX),
                            duration.subsec_nanos(),
                        )
                    }
                }
            });
        PathState::Present {
            is_dir: meta.is_dir(),
            link_target,
            len: meta.len(),
            mtime_sec,
            mtime_nsec,
        }
    }
}
