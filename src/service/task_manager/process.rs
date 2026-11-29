//! Child-process supervision for blocking and asynchronous tracked tasks.
use std::{
    io,
    process::{Child, ExitStatus},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy)]
enum ChildState {
    Running,
    Reaped(ExitStatus),
}

pub struct ChildGuard {
    child: Child,
    process_group: bool,
    state: ChildState,
}

#[cfg(unix)]
fn kill_process_group(pid: u32) {
    if let Ok(raw) = i32::try_from(pid) {
        let _ = nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(raw),
            nix::sys::signal::Signal::SIGKILL,
        );
    }
}

#[cfg(any(
    target_os = "android",
    target_os = "freebsd",
    target_os = "haiku",
    all(target_os = "linux", not(target_env = "uclibc")),
))]
fn poll_exited_without_reaping(pid: u32) -> io::Result<bool> {
    use nix::{
        errno::Errno,
        sys::wait::{Id, WaitPidFlag, WaitStatus, waitid},
        unistd::Pid,
    };

    let raw = i32::try_from(pid)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "process ID out of range"))?;
    loop {
        match waitid(
            Id::Pid(Pid::from_raw(raw)),
            WaitPidFlag::WEXITED | WaitPidFlag::WNOWAIT | WaitPidFlag::WNOHANG,
        ) {
            Ok(WaitStatus::StillAlive) => return Ok(false),
            Ok(_) => return Ok(true),
            Err(Errno::EINTR) => continue,
            Err(error) => return Err(error.into()),
        }
    }
}

impl ChildGuard {
    pub fn new(child: Child) -> Self {
        Self {
            child,
            process_group: false,
            state: ChildState::Running,
        }
    }

    /// Spawn `command` in its own Unix process group so cancellation, timeouts,
    /// and drops terminate child helper processes along with the direct child.
    ///
    /// # Errors
    /// Reports process spawn failures.
    pub fn spawn_in_process_group(command: &mut std::process::Command) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            command.process_group(0);
        }
        let child = command.spawn()?;
        Ok(Self {
            child,
            process_group: true,
            state: ChildState::Running,
        })
    }

    /// Wait for the child to exit while honoring cancellation and timeout.
    ///
    /// When spawned in its own process group, the direct child stays un-reaped
    /// until process-group cleanup runs so its PGID cannot be recycled before
    /// `killpg` terminates lingering descendants.
    ///
    /// # Errors
    /// Reports wait I/O failures, cancellation (`ErrorKind::Interrupted`), or timeout (`ErrorKind::TimedOut`).
    pub fn wait(
        &mut self,
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> io::Result<ExitStatus> {
        if let ChildState::Reaped(status) = self.state {
            return Ok(status);
        }
        let start = Instant::now();
        let mut poll_ms = 2u64;
        loop {
            if let Some(status) = self.try_finish()? {
                return Ok(status);
            }
            if cancel.is_cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if start.elapsed() >= timeout {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(poll_ms));
            poll_ms = (poll_ms * 2).min(10);
        }
    }

    fn try_finish(&mut self) -> io::Result<Option<ExitStatus>> {
        #[cfg(any(
            target_os = "android",
            target_os = "freebsd",
            target_os = "haiku",
            all(target_os = "linux", not(target_env = "uclibc")),
        ))]
        if self.process_group {
            let pid = self.child.id();
            if poll_exited_without_reaping(pid)? {
                // Leader PID is still pinned as an un-reaped zombie, so `killpg` is PID-reuse-safe.
                kill_process_group(pid);
                let status = self.child.wait()?;
                self.state = ChildState::Reaped(status);
                return Ok(Some(status));
            }
            return Ok(None);
        }

        if let Some(status) = self.child.try_wait()? {
            self.state = ChildState::Reaped(status);
            return Ok(Some(status));
        }
        Ok(None)
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if matches!(self.state, ChildState::Reaped(_)) {
            return;
        }
        #[cfg(unix)]
        if self.process_group {
            // Even if the direct child already exited, it has not been reaped yet,
            // so its PID/PGID remains pinned and safe to signal before reaping.
            kill_process_group(self.child.id());
            let _ = self.child.kill();
            match self.child.wait() {
                Ok(status) => self.state = ChildState::Reaped(status),
                Err(error) => eprintln!("Cannot reap child during cleanup: {error}"),
            }
            return;
        }
        if let Ok(Some(status)) = self.child.try_wait() {
            self.state = ChildState::Reaped(status);
            return;
        }
        if let Err(error) = self.child.kill() {
            eprintln!("Cannot stop child during cleanup: {error}");
        }
        match self.child.wait() {
            Ok(status) => self.state = ChildState::Reaped(status),
            Err(error) => eprintln!("Cannot reap child during cleanup: {error}"),
        }
    }
}

const MAX_OUTPUT_BYTES: u64 = 16 * 1024 * 1024;

async fn read_bounded<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    limit: u64,
) -> io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;

    let mut buf = Vec::new();
    (&mut reader).take(limit).read_to_end(&mut buf).await?;
    if buf.len() as u64 == limit {
        // Drain excess bytes into a fixed buffer so the child neither stalls on
        // a full pipe nor hits SIGPIPE while buffered output stays bounded.
        let mut discard = [0u8; 8192];
        while reader.read(&mut discard).await? > 0 {}
    }
    Ok(buf)
}

struct AsyncProcessGroup {
    child: tokio::process::Child,
}

impl AsyncProcessGroup {
    async fn terminate(&mut self) -> io::Result<()> {
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            // The direct child has not been reaped yet, so `pid` (its PGID) cannot be recycled.
            kill_process_group(pid);
        }
        if let Err(error) = self.child.start_kill()
            && error.kind() != io::ErrorKind::InvalidInput
        {
            return Err(error);
        }
        self.child.wait().await?;
        Ok(())
    }
}

impl Drop for AsyncProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            kill_process_group(pid);
        }
    }
}

enum CaptureEvent {
    Stdout(io::Result<Vec<u8>>),
    Stderr(io::Result<Vec<u8>>),
    Cancelled,
    TimedOut,
}

enum WaitEvent {
    Exited(io::Result<ExitStatus>),
    Cancelled,
    TimedOut,
}

/// Capture a child and reap it on cancellation or timeout. On Unix, its process
/// group is terminated together. Call inside a tracked task; do not abort that
/// task while it is terminating the child.
///
/// The direct child is kept un-reaped until stdout/stderr reach EOF so its
/// process-group ID stays pinned in the process table if it exits before a
/// pipe-holding descendant.
///
/// # Errors
/// Reports process spawn or pipe I/O failures, cancellation (`ErrorKind::Interrupted`), or timeout (`ErrorKind::TimedOut`).
pub async fn output(
    command: &mut tokio::process::Command,
    cancel: &CancellationToken,
    timeout: Duration,
) -> io::Result<std::process::Output> {
    if cancel.is_cancelled() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let stdout = child.stdout.take().expect("stdout was configured as piped");
    let stderr = child.stderr.take().expect("stderr was configured as piped");
    let mut process = AsyncProcessGroup { child };
    let read_out = read_bounded(stdout, MAX_OUTPUT_BYTES);
    let read_err = read_bounded(stderr, MAX_OUTPUT_BYTES);
    tokio::pin!(read_out, read_err);

    let mut out_result: Option<io::Result<Vec<u8>>> = None;
    let mut err_result: Option<io::Result<Vec<u8>>> = None;

    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);

    while out_result.is_none() || err_result.is_none() {
        if cancel.is_cancelled() {
            process.terminate().await?;
            return Err(io::ErrorKind::Interrupted.into());
        }
        let event = tokio::select! {
            res = &mut read_out, if out_result.is_none() => CaptureEvent::Stdout(res),
            res = &mut read_err, if err_result.is_none() => CaptureEvent::Stderr(res),
            _ = cancel.cancelled() => CaptureEvent::Cancelled,
            _ = &mut deadline => CaptureEvent::TimedOut,
        };
        match event {
            CaptureEvent::Stdout(res) => out_result = Some(res),
            CaptureEvent::Stderr(res) => err_result = Some(res),
            CaptureEvent::Cancelled => {
                process.terminate().await?;
                return Err(io::ErrorKind::Interrupted.into());
            }
            CaptureEvent::TimedOut => {
                process.terminate().await?;
                return Err(io::ErrorKind::TimedOut.into());
            }
        }
    }

    if cancel.is_cancelled() {
        process.terminate().await?;
        return Err(io::ErrorKind::Interrupted.into());
    }
    let wait_event = tokio::select! {
        res = process.child.wait() => WaitEvent::Exited(res),
        _ = cancel.cancelled() => WaitEvent::Cancelled,
        _ = &mut deadline => WaitEvent::TimedOut,
    };
    let status = match wait_event {
        WaitEvent::Exited(res) => res?,
        WaitEvent::Cancelled => {
            process.terminate().await?;
            return Err(io::ErrorKind::Interrupted.into());
        }
        WaitEvent::TimedOut => {
            process.terminate().await?;
            return Err(io::ErrorKind::TimedOut.into());
        }
    };

    Ok(std::process::Output {
        status,
        stdout: out_result.expect("loop exits only once stdout is collected")?,
        stderr: err_result.expect("loop exits only once stderr is collected")?,
    })
}

#[cfg(test)]
mod tests;
