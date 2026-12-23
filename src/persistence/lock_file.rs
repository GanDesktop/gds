//! Cross-process advisory lock-file helpers (`O_NOFOLLOW`, `O_CLOEXEC`, bounded `try_lock`).

use std::{
    fs::{self, OpenOptions},
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Outcome of a bounded advisory-lock acquisition attempt.
#[derive(Debug)]
pub enum LockError {
    /// Another holder kept the lock until the caller's deadline elapsed.
    TimedOut,
    /// The caller's cancellation predicate became true while waiting for the lock.
    Cancelled,
    /// An underlying operating-system I/O error occurred while locking.
    Io(io::Error),
}

/// Returns the `.lock` sidecar path associated with `path`.
#[must_use]
pub fn sidecar_path(path: &Path) -> PathBuf {
    let mut lock_path = path.as_os_str().to_owned();
    lock_path.push(".lock");
    PathBuf::from(lock_path)
}

/// Opens or creates an advisory lock file without following symlinks or leaking its descriptor
/// across `exec`.
///
/// `flock` is tied to the open file description, so an inherited descriptor keeps the lock held
/// after the parent closes its copy; `O_CLOEXEC` closes the descriptor on `exec`, and
/// `O_NOFOLLOW` prevents opening through a symlink.
///
/// # Errors
/// Returns an [`io::Error`] if the lock file cannot be opened or created (including symlink
/// rejection on Unix via `ELOOP`).
pub fn open(path: &Path) -> io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_CLOEXEC);
    }
    options.open(path)
}

/// Repeatedly tries to acquire an exclusive advisory lock on `file` until `deadline` or
/// cancellation.
///
/// # Errors
/// Returns [`LockError::Cancelled`] when `is_cancelled` reports cancellation,
/// [`LockError::TimedOut`] when the lock stays held past `deadline`, or [`LockError::Io`] on
/// operating-system locking failures.
pub fn acquire_until(
    file: &fs::File,
    deadline: Instant,
    poll_interval: Duration,
    mut is_cancelled: impl FnMut() -> bool,
) -> Result<(), LockError> {
    loop {
        if is_cancelled() {
            return Err(LockError::Cancelled);
        }
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Err(LockError::TimedOut);
                }
                std::thread::sleep(poll_interval);
            }
            Err(fs::TryLockError::Error(error)) => return Err(LockError::Io(error)),
        }
    }
}
