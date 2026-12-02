//! Concurrency-bounded external thumbnailer process execution and output validation.

use std::{
    fs::{self, File},
    io,
    path::Path,
    process::{Command, Stdio},
    sync::{Condvar, Mutex},
    time::Duration,
};

use image::RgbaImage;
use tokio_util::sync::CancellationToken;

use crate::persistence::regular_file::{self, SymlinkPolicy};

use super::{
    super::{EDGE, Error, cache, image as thumb_image},
    SandboxMode, ThumbnailerSpec,
    exec::expand_exec_argv,
    sandbox::build_bwrap_thumbnailer_args,
};

const ERROR_BYTES: u64 = 4 * 1024;
const MAX_OUTPUT_PNG_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CONCURRENT_EXTERNAL: usize = 2;

/// Limits concurrent external thumbnailer processes across all windows using this quota.
#[derive(Debug, Default)]
pub struct ExternalSemaphore {
    active: Mutex<usize>,
    ready: Condvar,
}

// A runner attached to a different quota has different scheduling behavior.
impl PartialEq for ExternalSemaphore {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
impl Eq for ExternalSemaphore {}

pub(super) struct ExternalPermit<'a>(&'a ExternalSemaphore);

impl ExternalSemaphore {
    pub(super) fn acquire(&self, cancel: &CancellationToken) -> Result<ExternalPermit<'_>, Error> {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *guard >= MAX_CONCURRENT_EXTERNAL {
            if cancel.is_cancelled() {
                return Err(Error::Io(std::io::ErrorKind::Interrupted.into()));
            }
            let (next, _) = self
                .ready
                .wait_timeout(guard, Duration::from_millis(10))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard = next;
        }
        *guard += 1;
        Ok(ExternalPermit(self))
    }
}

impl Drop for ExternalPermit<'_> {
    fn drop(&mut self) {
        let mut guard = self
            .0
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = guard.saturating_sub(1);
        self.0.ready.notify_one();
    }
}

fn is_symlink_rejection(error: &io::Error) -> bool {
    #[cfg(unix)]
    {
        if error.raw_os_error() == Some(nix::libc::ELOOP) {
            return true;
        }
        #[cfg(target_os = "freebsd")]
        if error.raw_os_error() == Some(nix::libc::EMLINK) {
            return true;
        }
    }
    #[cfg(not(unix))]
    let _ = error;
    false
}

pub(super) fn run_thumbnailer(
    sandbox: &SandboxMode,
    spec: &ThumbnailerSpec,
    host_input: &Path,
    timeout: Duration,
    cancel: &CancellationToken,
) -> Result<RgbaImage, Error> {
    let temp = tempfile::tempdir()?;
    let out_dir = temp.path().join("out");
    fs::create_dir_all(&out_dir)?;
    let out_file = out_dir.join("thumb.png");
    let stderr_path = temp.path().join("stderr.log");
    let stderr = File::create(&stderr_path)?;

    let mut cmd = match sandbox {
        SandboxMode::Bwrap(bwrap) => {
            let bwrap_args = build_bwrap_thumbnailer_args(spec, host_input, &out_dir, EDGE)?;
            let mut cmd = Command::new(bwrap);
            cmd.env_remove("LD_LIBRARY_PATH").args(&bwrap_args);
            cmd
        }
        SandboxMode::Unsandboxed => {
            let input_uri = cache::file_uri(host_input).map_err(|err| {
                Error::ExternalToolUnavailable(format!("invalid input URI: {err}"))
            })?;
            let argv = expand_exec_argv(
                &spec.exec_argv,
                &spec.info.executable,
                host_input,
                &input_uri,
                &out_file,
                EDGE,
            );
            let Some((program, rest)) = argv.split_first() else {
                return Err(Error::ExternalToolUnavailable(format!(
                    "{} has empty Exec command",
                    spec.info.id
                )));
            };
            let mut cmd = Command::new(program);
            cmd.env_remove("LD_LIBRARY_PATH")
                .args(rest)
                .current_dir(temp.path())
                .env("TMPDIR", temp.path());
            cmd
        }
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr);

    let mut child =
        crate::service::task_manager::process::ChildGuard::spawn_in_process_group(&mut cmd)
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => match sandbox {
                    SandboxMode::Bwrap(_) => Error::SandboxUnavailable,
                    SandboxMode::Unsandboxed => Error::ExternalToolUnavailable(format!(
                        "{} executable not found",
                        spec.info.id
                    )),
                },
                io::ErrorKind::PermissionDenied => match sandbox {
                    SandboxMode::Bwrap(_) => Error::SandboxUnavailable,
                    SandboxMode::Unsandboxed => Error::ExternalToolUnavailable(format!(
                        "{} executable is not runnable: {error}",
                        spec.info.id
                    )),
                },
                _ => Error::Io(error),
            })?;
    let status = child.wait(cancel, timeout).map_err(|error| {
        if error.kind() == io::ErrorKind::TimedOut {
            Error::ExternalTimeout
        } else {
            Error::Io(error)
        }
    })?;

    let read_stderr_detail = || {
        regular_file::read_prefix(&stderr_path, ERROR_BYTES, SymlinkPolicy::Reject)
            .map(|read| String::from_utf8_lossy(&read.contents).trim().to_owned())
            .unwrap_or_default()
    };

    if !status.success() {
        let detail = read_stderr_detail();
        let text = if detail.is_empty() {
            format!("{} exited with {status}", spec.info.id)
        } else {
            format!("{} ({status}): {detail}", spec.info.id)
        };
        let tool_error = matches!(status.code(), Some(126 | 127))
            || status.code().is_none()
            || (matches!(sandbox, SandboxMode::Bwrap(_)) && detail.starts_with("bwrap:"));
        return Err(if tool_error {
            Error::ExternalToolUnavailable(text)
        } else {
            Error::ExternalFailed(text)
        });
    }

    let read = regular_file::read_bounded(&out_file, MAX_OUTPUT_PNG_BYTES, SymlinkPolicy::Reject)
        .map_err(|error| match error.kind() {
        io::ErrorKind::InvalidData => Error::TooLarge,
        io::ErrorKind::NotFound => {
            let detail = read_stderr_detail();
            let text = if detail.is_empty() {
                format!(
                    "{} exited with {status} without writing output",
                    spec.info.id
                )
            } else {
                format!("{} ({status}): {detail}", spec.info.id)
            };
            Error::ExternalFailed(text)
        }
        io::ErrorKind::InvalidInput | io::ErrorKind::IsADirectory => {
            Error::ExternalFailed(format!("{} did not produce a regular file", spec.info.id))
        }
        _ if is_symlink_rejection(&error) => Error::ExternalFailed(format!(
            "{} produced a symbolic link instead of a regular file",
            spec.info.id
        )),
        _ => Error::Io(error),
    })?;
    if read.contents.is_empty() {
        return Err(Error::ExternalFailed(format!(
            "{} produced an empty thumbnail",
            spec.info.id
        )));
    }
    thumb_image::load_png_bounded(&read.contents).map_err(|err| match err {
        Error::TooLarge => Error::TooLarge,
        other => Error::ExternalFailed(format!("{} produced invalid PNG: {other}", spec.info.id)),
    })
}
