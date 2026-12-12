//! Process-group supervised background command execution and drop-in script invocation builder.

use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    sync::watch,
};
use tokio_util::sync::CancellationToken;

use crate::service::desktop::entry::sanitize_display_text;

use super::{matcher::SelectionContext, model::TargetSurface};

const OUTPUT_TAIL_LIMIT: usize = 8 * 1024;
const PIPE_CHUNK_BYTES: usize = 2048;
const MAX_DETAIL_CHARS: usize = 160;
#[cfg(unix)]
const SIGTERM_GRACE: Duration = Duration::from_millis(250);

/// One fully resolved executable invocation ready for `execve`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundCommand {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
}

/// Errors produced when building a drop-in script invocation from a right-click context.
#[derive(Debug, thiserror::Error)]
pub enum ScriptCommandError {
    #[error("script `{script}` requires a local filesystem path")]
    MissingLocalPath { script: String },
    #[error("script `{script}` requires a local working directory")]
    MissingWorkingDirectory { script: String },
}

/// Build a [`BackgroundCommand`] for a drop-in executable under `scripts/`.
///
/// Selected local paths (or `current_dir` when invoked on a directory background) are passed as
/// positional `argv`, and `GDS_FILES_*` environment variables are populated with the current
/// surface, working directory, selected count, selected paths, and selected URIs.
///
/// # Errors
/// Returns [`ScriptCommandError`] if a local working directory or local target path is unavailable.
pub fn build_script_command(
    script_path: &Path,
    ctx: &SelectionContext<'_>,
    home: Option<&Path>,
) -> Result<BackgroundCommand, ScriptCommandError> {
    let script_name = script_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| script_path.display().to_string());

    let cwd = ctx
        .current_dir
        .or_else(|| ctx.items.first().and_then(|item| item.parent_dir))
        .or(home)
        .filter(|path| path.is_absolute())
        .map(Path::to_path_buf)
        .ok_or_else(|| ScriptCommandError::MissingWorkingDirectory {
            script: script_name.clone(),
        })?;

    let args = match ctx.surface {
        TargetSurface::Background => vec![
            ctx.current_dir
                .map(|p| p.as_os_str().to_owned())
                .ok_or_else(|| ScriptCommandError::MissingWorkingDirectory {
                    script: script_name.clone(),
                })?,
        ],
        TargetSurface::Selection | TargetSurface::Both => {
            let mut out = Vec::with_capacity(ctx.items.len());
            for item in ctx.items {
                let path = item
                    .path
                    .ok_or_else(|| ScriptCommandError::MissingLocalPath {
                        script: script_name.clone(),
                    })?;
                out.push(path.as_os_str().to_owned());
            }
            out
        }
    };

    let env = build_script_env(ctx);

    Ok(BackgroundCommand {
        program: script_path.as_os_str().to_owned(),
        args,
        cwd,
        env,
    })
}

fn build_script_env(ctx: &SelectionContext<'_>) -> Vec<(OsString, OsString)> {
    let mut env = Vec::with_capacity(5);
    let surface_str = match ctx.surface {
        TargetSurface::Background => "background",
        TargetSurface::Selection | TargetSurface::Both => "selection",
    };
    env.push((
        OsString::from("GDS_FILES_SURFACE"),
        OsString::from(surface_str),
    ));
    if let Some(dir) = ctx.current_dir {
        env.push((
            OsString::from("GDS_FILES_CURRENT_DIR"),
            dir.as_os_str().to_owned(),
        ));
    }
    env.push((
        OsString::from("GDS_FILES_SELECTED_COUNT"),
        OsString::from(ctx.items.len().to_string()),
    ));

    let mut joined_paths = OsString::new();
    for item in ctx.items {
        if let Some(path) = item.path {
            if !joined_paths.is_empty() {
                joined_paths.push("\n");
            }
            joined_paths.push(path.as_os_str());
        }
    }
    env.push((OsString::from("GDS_FILES_SELECTED_PATHS"), joined_paths));

    let joined_uris = ctx
        .items
        .iter()
        .map(|item| item.uri)
        .collect::<Vec<_>>()
        .join("\n");
    env.push((
        OsString::from("GDS_FILES_SELECTED_URIS"),
        OsString::from(joined_uris),
    ));
    env
}

/// Result of a completed supervised background command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundOutcome {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

impl BackgroundOutcome {
    #[must_use]
    pub fn success(&self) -> bool {
        self.status.success()
    }

    /// Short sanitized summary extracted from the last non-empty output line.
    #[must_use]
    pub fn summary_line(&self) -> Option<String> {
        let source = if self.success() {
            if !self.stdout.trim().is_empty() {
                &self.stdout
            } else {
                &self.stderr
            }
        } else if !self.stderr.trim().is_empty() {
            &self.stderr
        } else {
            &self.stdout
        };
        source
            .lines()
            .rev()
            .map(sanitize_display_text)
            .find(|line| !line.is_empty())
            .map(|line| truncate_chars(&line, MAX_DETAIL_CHARS))
    }
}

/// Failure modes for a supervised background command.
#[derive(Debug, thiserror::Error)]
pub enum BackgroundError {
    #[error("cancelled")]
    Cancelled,
    #[error("timed out after {}s", .0.as_secs())]
    TimedOut(Duration),
    #[error("cannot launch command: {0}")]
    Spawn(#[source] io::Error),
    #[error("process I/O error: {0}")]
    Io(#[source] io::Error),
}

struct ProcessGroupGuard {
    child: tokio::process::Child,
}

impl ProcessGroupGuard {
    async fn terminate(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id()
            && let Ok(raw) = i32::try_from(pid)
        {
            let pgid = nix::unistd::Pid::from_raw(raw);
            let _ = nix::sys::signal::killpg(pgid, nix::sys::signal::Signal::SIGTERM);
            if tokio::time::timeout(SIGTERM_GRACE, self.child.wait())
                .await
                .is_ok()
            {
                return;
            }
            let _ = nix::sys::signal::killpg(pgid, nix::sys::signal::Signal::SIGKILL);
        }
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id()
            && let Ok(raw) = i32::try_from(pid)
        {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(raw),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }
}

struct TailBuffer {
    bytes: Vec<u8>,
    limit: usize,
    pending_line: String,
}

impl TailBuffer {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
            pending_line: String::new(),
        }
    }

    fn push(&mut self, chunk: &[u8]) -> Option<String> {
        if chunk.len() >= self.limit {
            self.bytes.clear();
            self.bytes
                .extend_from_slice(&chunk[chunk.len() - self.limit..]);
        } else {
            let total = self.bytes.len() + chunk.len();
            if total > self.limit {
                self.bytes.drain(..total - self.limit);
            }
            self.bytes.extend_from_slice(chunk);
        }

        let text = String::from_utf8_lossy(chunk);
        let mut latest_line: Option<String> = None;
        for part in text.split('\n') {
            if let Some(clean) = Self::extract_line(&mut self.pending_line, part) {
                latest_line = Some(clean);
            }
        }
        // Keep incomplete trailing fragment only when chunk did not end with `\n`.
        if text.ends_with('\n') {
            self.pending_line.clear();
        } else if let Some(last) = text.rsplit('\n').next() {
            self.pending_line.clear();
            self.pending_line.push_str(last);
            if self.pending_line.len() > MAX_DETAIL_CHARS * 4 {
                let keep = self.pending_line.len() - MAX_DETAIL_CHARS * 4;
                let cut = self.pending_line.ceil_char_boundary(keep);
                self.pending_line.drain(..cut);
            }
        }
        latest_line
    }

    fn extract_line(pending: &mut String, piece: &str) -> Option<String> {
        let combined = if pending.is_empty() {
            piece.to_owned()
        } else {
            let mut s = std::mem::take(pending);
            s.push_str(piece);
            s
        };
        let clean = sanitize_display_text(&combined);
        (!clean.is_empty()).then(|| truncate_chars(&clean, MAX_DETAIL_CHARS))
    }

    fn into_string(self) -> String {
        String::from_utf8_lossy(&self.bytes).trim().to_owned()
    }
}

/// Run `command` inside an isolated Unix process group, streaming its latest output line into
/// `detail_tx` and honoring both `cancel` and optional `timeout`.
///
/// The direct child stays un-reaped until both pipes reach EOF so its PGID cannot be recycled
/// while descendants still hold stdout/stderr open.
///
/// # Errors
/// Returns [`BackgroundError`] on spawn failure, I/O error, cancellation, or timeout.
pub async fn run_background_command(
    command: &BackgroundCommand,
    cancel: &CancellationToken,
    timeout: Option<Duration>,
    detail_tx: &watch::Sender<Option<String>>,
) -> Result<BackgroundOutcome, BackgroundError> {
    if cancel.is_cancelled() {
        return Err(BackgroundError::Cancelled);
    }

    let mut cmd = Command::new(&command.program);
    cmd.args(&command.args)
        .current_dir(&command.cwd)
        .env_remove("LD_LIBRARY_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (key, value) in &command.env {
        cmd.env(key, value);
    }
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = cmd.spawn().map_err(BackgroundError::Spawn)?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let mut process = ProcessGroupGuard { child };

    let mut stdout_tail = TailBuffer::new(OUTPUT_TAIL_LIMIT);
    let mut stderr_tail = TailBuffer::new(OUTPUT_TAIL_LIMIT);
    let mut out_buf = [0u8; PIPE_CHUNK_BYTES];
    let mut err_buf = [0u8; PIPE_CHUNK_BYTES];

    let sleep_fut = async {
        match timeout {
            Some(dur) => tokio::time::sleep(dur).await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(sleep_fut);

    enum PipeEvent {
        Stdout(io::Result<usize>),
        Stderr(io::Result<usize>),
        Cancelled,
        TimedOut,
    }

    while stdout.is_some() || stderr.is_some() {
        if cancel.is_cancelled() {
            process.terminate().await;
            return Err(BackgroundError::Cancelled);
        }
        let event = tokio::select! {
            res = read_opt(&mut stdout, &mut out_buf), if stdout.is_some() => PipeEvent::Stdout(res),
            res = read_opt(&mut stderr, &mut err_buf), if stderr.is_some() => PipeEvent::Stderr(res),
            () = cancel.cancelled() => PipeEvent::Cancelled,
            () = &mut sleep_fut => PipeEvent::TimedOut,
        };
        match event {
            PipeEvent::Stdout(Ok(0)) => stdout = None,
            PipeEvent::Stdout(Ok(n)) => {
                if let Some(line) = stdout_tail.push(&out_buf[..n]) {
                    detail_tx.send_replace(Some(line));
                }
            }
            PipeEvent::Stdout(Err(_)) => stdout = None,
            PipeEvent::Stderr(Ok(0)) => stderr = None,
            PipeEvent::Stderr(Ok(n)) => {
                if let Some(line) = stderr_tail.push(&err_buf[..n]) {
                    detail_tx.send_replace(Some(line));
                }
            }
            PipeEvent::Stderr(Err(_)) => stderr = None,
            PipeEvent::Cancelled => {
                process.terminate().await;
                return Err(BackgroundError::Cancelled);
            }
            PipeEvent::TimedOut => {
                process.terminate().await;
                return Err(BackgroundError::TimedOut(timeout.unwrap_or_default()));
            }
        }
    }

    enum WaitEvent {
        Exited(io::Result<ExitStatus>),
        Cancelled,
        TimedOut,
    }

    let wait_event = tokio::select! {
        res = process.child.wait() => WaitEvent::Exited(res),
        () = cancel.cancelled() => WaitEvent::Cancelled,
        () = &mut sleep_fut => WaitEvent::TimedOut,
    };
    let status = match wait_event {
        WaitEvent::Exited(res) => res.map_err(BackgroundError::Io)?,
        WaitEvent::Cancelled => {
            process.terminate().await;
            return Err(BackgroundError::Cancelled);
        }
        WaitEvent::TimedOut => {
            process.terminate().await;
            return Err(BackgroundError::TimedOut(timeout.unwrap_or_default()));
        }
    };

    Ok(BackgroundOutcome {
        status,
        stdout: stdout_tail.into_string(),
        stderr: stderr_tail.into_string(),
    })
}

async fn read_opt<R: AsyncRead + Unpin>(
    reader: &mut Option<R>,
    buf: &mut [u8],
) -> io::Result<usize> {
    reader
        .as_mut()
        .expect("select guard ensures reader is Some")
        .read(buf)
        .await
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}
