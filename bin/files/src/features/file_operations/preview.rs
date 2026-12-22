//! Private read-only local cache for virtual files (remote or archive) opened in external apps.

use std::{
    collections::HashSet,
    io,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

use gds::service::task_manager::Scope;

const DEFAULT_PREVIEW_SUBDIR: &str = "preview";
const LEGACY_PREVIEW_SUBDIR: &str = "remote-preview";
const ARCHIVE_PREVIEW_SUBDIR: &str = "archive-preview";
const SWEEP_SUBDIRS: &[&str] = &[
    DEFAULT_PREVIEW_SUBDIR,
    LEGACY_PREVIEW_SUBDIR,
    ARCHIVE_PREVIEW_SUBDIR,
];

/// Directories retained for external viewers until Files drains its process tasks.
#[derive(Clone, Debug, Default)]
pub(crate) struct PreviewSession(Arc<Mutex<Vec<PathBuf>>>);

/// Managed, private (`0o700`), read-only (`0o400`) cache for virtual files opened via desktop
/// handlers under `$XDG_CACHE_HOME/gds/files/<subdir>/<random-id>/<filename>`.
#[derive(Clone, Debug)]
pub(crate) struct PreviewStore {
    session: PreviewSession,
    root: PathBuf,
}

/// Owned per-open preview directory. Dropping before [`Self::seal_and_register`] removes the
/// directory automatically so failed or cancelled stagings never leave stale copies behind.
pub(crate) struct PreviewDir {
    session: PreviewSession,
    dir: PathBuf,
    retained: bool,
}

impl PreviewDir {
    pub(crate) fn path(&self) -> &Path {
        &self.dir
    }

    /// Mark the staged regular file read-only (`0o400` on Unix) so edits are not silently lost
    /// in an un-synced cache file, and register its parent directory for cleanup on normal app exit.
    ///
    /// # Errors
    /// Rejects symlinks or non-regular targets and reports permission failures.
    pub(crate) fn seal_and_register(mut self, file_path: &Path) -> io::Result<PathBuf> {
        if file_path.parent() != Some(self.dir.as_path()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "preview file is outside its allocated preview directory",
            ));
        }
        let meta = std::fs::symlink_metadata(file_path)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "staged preview is not a regular file",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(file_path, std::fs::Permissions::from_mode(0o400))?;
        }
        #[cfg(not(unix))]
        {
            let mut perms = meta.permissions();
            perms.set_readonly(true);
            std::fs::set_permissions(file_path, perms)?;
        }
        self.retained = true;
        {
            let mut tracked = self
                .session
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            tracked.push(self.dir.clone());
        }
        Ok(file_path.to_path_buf())
    }

    /// Immediately remove this preview directory (for cancelled or failed stagings).
    ///
    /// # Errors
    /// Reports directory cleanup errors other than `NotFound`.
    pub(crate) fn cleanup(mut self) -> io::Result<()> {
        self.retained = true;
        remove_preview_tree(&self.dir)
    }
}

impl Drop for PreviewDir {
    fn drop(&mut self) {
        if !self.retained {
            let _ = remove_preview_tree(&self.dir);
        }
    }
}

/// RAII guard offloading [`PreviewDir`] cleanup onto `scope.spawn_blocking_named` on both
/// explicit cancellation/failure and unexpected future drop, preventing synchronous filesystem
/// cleanup on a Tokio async worker thread.
pub(crate) struct PreviewDirGuard {
    scope: Scope,
    dir: Option<PreviewDir>,
}

impl PreviewDirGuard {
    pub(crate) fn new(scope: Scope, dir: PreviewDir) -> Self {
        Self {
            scope,
            dir: Some(dir),
        }
    }

    pub(crate) fn path(&self) -> Option<&Path> {
        self.dir.as_ref().map(PreviewDir::path)
    }

    pub(crate) fn take(&mut self) -> Option<PreviewDir> {
        self.dir.take()
    }

    pub(crate) async fn cleanup_now(&mut self) {
        if let Some(dir) = self.dir.take() {
            let _ = self
                .scope
                .spawn_blocking_named("Clean up preview", move || {
                    let _ = dir.cleanup();
                })
                .await;
        }
    }
}

impl Drop for PreviewDirGuard {
    fn drop(&mut self) {
        if let Some(dir) = self.dir.take() {
            drop(
                self.scope
                    .spawn_blocking_named("Clean up dropped preview", move || {
                        let _ = dir.cleanup();
                    }),
            );
        }
    }
}

impl PreviewSession {
    /// Resolve the default `$XDG_CACHE_HOME/gds/files/preview` store location.
    ///
    /// # Errors
    /// Returns [`io::ErrorKind::NotFound`] when the user cache directory cannot be determined.
    pub(crate) fn store(&self) -> io::Result<PreviewStore> {
        self.store_named(DEFAULT_PREVIEW_SUBDIR)
    }

    /// Resolve `$XDG_CACHE_HOME/gds/files/<subdir>` for a single normal directory name.
    ///
    /// # Errors
    /// Returns [`io::ErrorKind::InvalidInput`] if `subdir` is not a single normal path segment,
    /// or [`io::ErrorKind::NotFound`] when the user cache directory cannot be determined.
    pub(crate) fn store_named(&self, subdir: &str) -> io::Result<PreviewStore> {
        let mut components = Path::new(subdir).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(_)), None) => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "preview store subdirectory must be a single path segment",
                ));
            }
        }
        let base = directories::BaseDirs::new().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "cannot resolve XDG cache directory for previews",
            )
        })?;
        Ok(self.with_root(base.cache_dir().join("gds").join("files").join(subdir)))
    }

    pub(crate) fn with_root(&self, root: PathBuf) -> PreviewStore {
        PreviewStore {
            root,
            session: self.clone(),
        }
    }

    /// Spawn a background startup sweep that cleans up stale preview subdirectories left behind
    /// by prior crashed sessions (across both `preview` and legacy `remote-preview`) without
    /// disturbing live sibling processes.
    pub(crate) fn spawn_startup_sweep(&self, tasks: &Scope) {
        let session = self.clone();
        drop(tasks.spawn_blocking_named("Sweep stale previews", move || {
            for subdir in SWEEP_SUBDIRS {
                let store = match session.store_named(subdir) {
                    Ok(store) => store,
                    Err(error) => {
                        tracing::debug!(subdir, %error, "skipping preview startup sweep");
                        return;
                    }
                };
                if let Err(error) = store.sweep_stale() {
                    tracing::warn!(subdir, %error, "failed to sweep stale preview cache");
                }
            }
        }));
    }

    /// Remove all preview directories created during this process session (called on normal exit).
    pub(crate) fn cleanup(&self) {
        let dirs: Vec<PathBuf> = {
            let mut tracked = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut *tracked)
        };
        for dir in dirs {
            if let Err(error) = remove_preview_tree(&dir) {
                tracing::debug!(path = %dir.display(), %error, "could not remove session preview");
            }
        }
    }
}

impl PreviewStore {
    /// Ensure the private root directory exists with `0o700` permissions, verified ownership, and
    /// no symlink components at the root, then allocate a randomized `0o700` per-open subdirectory.
    ///
    /// Must run on a supervised blocking worker (never on the UI thread).
    ///
    /// # Errors
    /// Reports directory creation, permission, ownership, or symlink-validation failures.
    pub(crate) fn allocate(&self) -> io::Result<PreviewDir> {
        ensure_private_preview_root(&self.root)?;
        let prefix = format!("p{}-", std::process::id());
        let tempdir = tempfile::Builder::new()
            .prefix(&prefix)
            .rand_bytes(12)
            .tempdir_in(&self.root)?;
        let dir = tempdir.keep();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(PreviewDir {
            session: self.session.clone(),
            dir,
            retained: false,
        })
    }

    /// Remove stale subdirectories left in this store by dead/crashed processes.
    ///
    /// # Errors
    /// Reports root validation or directory enumeration failures.
    pub(crate) fn sweep_stale(&self) -> io::Result<usize> {
        match std::fs::symlink_metadata(&self.root) {
            Ok(meta) => {
                verify_private_preview_root_metadata(&self.root, &meta)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        }
        let tracked: HashSet<PathBuf> = {
            self.session
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .cloned()
                .collect()
        };
        let current_pid = std::process::id();
        let mut removed = 0usize;
        for entry in std::fs::read_dir(&self.root)? {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            if tracked.contains(&path) {
                continue;
            }
            let name = entry.file_name();
            if let Some(pid) = parse_preview_dir_pid(&name.to_string_lossy())
                && (pid == current_pid || process_is_alive(pid))
            {
                continue;
            }
            if remove_preview_tree(&path).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }
}

fn ensure_private_preview_root(root: &Path) -> io::Result<()> {
    if let Some(parent) = root.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        match std::fs::DirBuilder::new().mode(0o700).create(root) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let meta = std::fs::symlink_metadata(root)?;
        verify_private_preview_root_metadata(root, &meta)?;
        if (meta.permissions().mode() & 0o777) != 0o700 {
            std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700))?;
            let recheck = std::fs::symlink_metadata(root)?;
            verify_private_preview_root_metadata(root, &recheck)?;
            if (recheck.permissions().mode() & 0o777) != 0o700 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "preview cache root could not be restricted to mode 0700",
                ));
            }
        }
    }
    #[cfg(not(unix))]
    {
        match std::fs::create_dir(root) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let meta = std::fs::symlink_metadata(root)?;
        verify_private_preview_root_metadata(root, &meta)?;
    }
    Ok(())
}

fn verify_private_preview_root_metadata(root: &Path, meta: &std::fs::Metadata) -> io::Result<()> {
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "preview cache root must be a real directory, not a symlink or file: {}",
                root.display()
            ),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let expected_uid = nix::unistd::geteuid().as_raw();
        if meta.uid() != expected_uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "preview cache root is not owned by the current user: {}",
                    root.display()
                ),
            ));
        }
    }
    Ok(())
}

fn parse_preview_dir_pid(name: &str) -> Option<u32> {
    let rest = name.strip_prefix('p')?;
    let (pid_text, _) = rest.split_once('-')?;
    pid_text.parse::<u32>().ok().filter(|pid| *pid > 0)
}

fn process_is_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let Ok(raw) = i32::try_from(pid) else {
            return false;
        };
        if raw <= 0 {
            return false;
        }
        match nix::sys::signal::kill(nix::unistd::Pid::from_raw(raw), None) {
            Ok(()) | Err(nix::errno::Errno::EPERM) => true,
            Err(_) => false,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

fn remove_preview_tree(path: &Path) -> io::Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        };
    }
    super::make_tree_removable(path)?;
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
mod tests;
