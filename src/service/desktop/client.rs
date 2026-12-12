//! Native desktop document and terminal operations.

use super::entry::{self, AuthorizedDesktopEntry, EntryKind};
use super::mime::MimeDatabase;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use super::portal;
use super::{Error, OpenContext, OpenMode, OpenOutcome};
use crate::service::task_manager::{self, Scope};

use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

const TERMINAL_PROBE_WINDOW: Duration = Duration::from_millis(200);
const POST_EXIT_DRAIN_WINDOW: Duration = Duration::from_millis(50);
const LATE_CRASH_WATCH_WINDOW: Duration = Duration::from_secs(10);
const TERMINAL_OUTPUT_LIMIT: usize = 8 * 1024;
const PIPE_CHUNK_BYTES: usize = 2048;

/// Callback notified when a detached command crashes with a non-zero exit status shortly after
/// detaching past the synchronous startup probe window.
pub type LateFailureHandler = Arc<dyn Fn(String) + Send + Sync>;

#[derive(Clone)]
pub struct Desktop {
    scope: Scope,
    mime: Option<Arc<MimeDatabase>>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    portal: Arc<tokio::sync::OnceCell<portal::Portal>>,
}

struct OpenedDocument {
    path: PathBuf,
    file: fs::File,
    writable: bool,
}

impl Desktop {
    /// Construct a desktop service backed by `scope` for all supervised blocking
    /// filesystem work and detached child reaping.
    #[must_use]
    pub fn new(scope: Scope) -> Self {
        Self {
            scope,
            mime: None,
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            portal: Arc::new(tokio::sync::OnceCell::new()),
        }
    }

    /// Classify files using the same installed MIME rules as the initiating browser.
    /// Standalone clients load the current rules on the blocking document-open worker.
    #[must_use]
    pub fn with_mime_database(mut self, mime: Arc<MimeDatabase>) -> Self {
        self.mime = Some(mime);
        self
    }

    /// Open a regular document, optionally asking the desktop to choose an application.
    ///
    /// Executable permissions on non-executable documents (for example on FAT/NTFS/SMB
    /// mounts) do not turn them into programs; executable binaries, scripts, and desktop
    /// launchers require the application chooser. Symbolic links are resolved before
    /// checking the target. On Linux and FreeBSD, execute this future on Tokio so the
    /// Portal connection uses its I/O backend.
    ///
    /// # Errors
    /// Returns an error for inaccessible/non-regular files, executables opened without
    /// a chooser, an unavailable chooser, or failures reported by the desktop opener.
    pub async fn open_file(&self, path: &Path, mode: OpenMode) -> Result<OpenOutcome, Error> {
        self.open_file_with_context(path, mode, OpenContext::default())
            .await
    }

    /// Open a regular document with optional XDG portal parent-window and activation-token
    /// context.
    ///
    /// # Errors
    /// Returns an error for inaccessible/non-regular files, executables opened without
    /// a chooser, an unavailable chooser, or failures reported by the desktop opener.
    pub async fn open_file_with_context(
        &self,
        path: &Path,
        mode: OpenMode,
        context: OpenContext,
    ) -> Result<OpenOutcome, Error> {
        if self.scope.token().is_cancelled() {
            return Ok(OpenOutcome::Cancelled);
        }
        let path_owned = path.to_owned();
        let desktop = self.clone();
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            let opened = match self
                .scope
                .spawn_blocking_named("Open desktop document", move || {
                    desktop.open_document(&path_owned, mode)
                })
                .await
            {
                Ok(result) => result?,
                Err(task_manager::Error::Closed(_)) => return Ok(OpenOutcome::Cancelled),
                Err(source) => {
                    return Err(Error::Io {
                        path: path.to_owned(),
                        source: std::io::Error::other(source),
                    });
                }
            };
            if self.scope.token().is_cancelled() {
                return Ok(OpenOutcome::Cancelled);
            }
            let access = if opened.writable {
                portal::FileAccess::Writable
            } else {
                portal::FileAccess::ReadOnly
            };
            self.portal
                .get_or_try_init(portal::Portal::connect)
                .await?
                .open_file(&opened.path, &opened.file, access, mode, &context)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        {
            let _ = context;
            let cancel = self.scope.token();
            match self
                .scope
                .spawn_blocking_named("Open desktop document", move || {
                    if cancel.is_cancelled() {
                        return Ok(OpenOutcome::Cancelled);
                    }
                    let opened = desktop.open_document(&path_owned, mode)?;
                    drop(opened.file);
                    if mode == OpenMode::ChooseApplication {
                        return Err(Error::UnsupportedChooser);
                    }
                    if cancel.is_cancelled() {
                        return Ok(OpenOutcome::Cancelled);
                    }
                    open::that_detached(&opened.path).map_err(|source| Error::OpenFile {
                        path: opened.path,
                        source,
                    })?;
                    Ok(OpenOutcome::Opened)
                })
                .await
            {
                Ok(result) => result,
                Err(task_manager::Error::Closed(_)) => Ok(OpenOutcome::Cancelled),
                Err(source) => Err(Error::Io {
                    path: path.to_owned(),
                    source: std::io::Error::other(source),
                }),
            }
        }
    }

    /// Open a URI (for example `https://` or `mailto:`) via the XDG `OpenURI`
    /// portal on Linux/FreeBSD or the platform default opener elsewhere.
    ///
    /// # Errors
    /// Reports invalid URIs, portal errors, or platform opener failures.
    pub async fn open_uri_with_context(
        &self,
        uri: &str,
        context: OpenContext,
    ) -> Result<OpenOutcome, Error> {
        if self.scope.token().is_cancelled() {
            return Ok(OpenOutcome::Cancelled);
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            self.portal
                .get_or_try_init(portal::Portal::connect)
                .await?
                .open_uri(uri, &context)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        {
            let _ = context;
            let uri_owned = uri.to_owned();
            let cancel = self.scope.token();
            match self
                .scope
                .spawn_blocking_named("Open desktop URI", move || {
                    if cancel.is_cancelled() {
                        return Ok(OpenOutcome::Cancelled);
                    }
                    open::that_detached(&uri_owned).map_err(|source| Error::OpenUri {
                        uri: uri_owned,
                        source,
                    })?;
                    Ok(OpenOutcome::Opened)
                })
                .await
            {
                Ok(result) => result,
                Err(task_manager::Error::Closed(_)) => Ok(OpenOutcome::Cancelled),
                Err(source) => Err(Error::Io {
                    path: PathBuf::from(uri),
                    source: std::io::Error::other(source),
                }),
            }
        }
    }

    /// Launch a verified FreeDesktop `.desktop` entry (`Type=Application` or `Type=Link`).
    ///
    /// Callers must present an unforgeable [`AuthorizedDesktopEntry`] proof token
    /// obtained from [`entry::DesktopEntryFile::authorize_trusted`] or
    /// [`entry::DesktopEntryFile::reverify_approved`].
    ///
    /// # Errors
    /// Reports missing `TryExec`, invalid `Exec=`, D-Bus activation errors, URI
    /// opener errors, or immediate process launch failures.
    pub async fn launch_desktop_entry(
        &self,
        authorized: &AuthorizedDesktopEntry,
        context: OpenContext,
    ) -> Result<OpenOutcome, Error> {
        if self.scope.token().is_cancelled() {
            return Ok(OpenOutcome::Cancelled);
        }
        let entry = authorized.entry();
        match entry.kind() {
            EntryKind::Link(link) => self.open_uri_with_context(&link.url, context).await,
            EntryKind::Application(app) => {
                if let Some(try_exec) = app.try_exec.as_deref() {
                    let program = try_exec.to_owned();
                    let available = match self
                        .scope
                        .spawn_blocking_named("Check desktop TryExec", move || {
                            entry::try_exec_available(&program)
                        })
                        .await
                    {
                        Ok(available) => available,
                        Err(task_manager::Error::Closed(_)) => return Ok(OpenOutcome::Cancelled),
                        Err(source) => {
                            return Err(Error::Io {
                                path: entry.path().to_path_buf(),
                                source: std::io::Error::other(source),
                            });
                        }
                    };
                    if !available {
                        return Err(entry::Error::TryExecNotFound {
                            path: entry.path().to_path_buf(),
                            program: try_exec.to_owned(),
                        }
                        .into());
                    }
                }

                if self.scope.token().is_cancelled() {
                    return Ok(OpenOutcome::Cancelled);
                }

                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                if let entry::LaunchTarget::Dbus {
                    bus_name,
                    fallback_exec,
                } = &app.launch
                {
                    match activate_dbus_application(bus_name, entry.path(), &context).await {
                        Ok(()) => return Ok(OpenOutcome::Opened),
                        Err(error) if fallback_exec.is_some() => {
                            tracing::warn!(
                                %error,
                                bus_name,
                                "D-Bus activation failed; falling back to Exec="
                            );
                        }
                        Err(error) => return Err(error.into()),
                    }
                }

                let argv = entry.expand_exec_args(&[])?;
                let explicit_dir = app.working_dir.clone();
                let resolved_entry_path = entry.resolved_path().to_path_buf();
                let working_dir = match self
                    .scope
                    .spawn_blocking_named("Resolve desktop launcher working directory", move || {
                        resolve_working_directory(explicit_dir.as_deref(), &resolved_entry_path)
                    })
                    .await
                {
                    Ok(dir) => dir,
                    Err(task_manager::Error::Closed(_)) => return Ok(OpenOutcome::Cancelled),
                    Err(source) => {
                        return Err(Error::Io {
                            path: entry.path().to_path_buf(),
                            source: std::io::Error::other(source),
                        });
                    }
                };
                if self.scope.token().is_cancelled() {
                    return Ok(OpenOutcome::Cancelled);
                }
                self.spawn_command_with_failure_handler(
                    &argv,
                    &working_dir,
                    app.terminal,
                    &[],
                    context.activation_token.as_deref(),
                    None,
                )
                .await?;
                Ok(OpenOutcome::Opened)
            }
        }
    }

    #[cfg(test)]
    fn document_path(path: &Path, mode: OpenMode) -> Result<PathBuf, Error> {
        Self::new(Scope::default())
            .open_document(path, mode)
            .map(|opened| opened.path)
    }

    /// # Errors
    /// Reports unavailable files and targets that require an explicit application.
    fn open_document(&self, path: &Path, mode: OpenMode) -> Result<OpenedDocument, Error> {
        let resolved = Self::resolve(path)?;
        #[cfg_attr(not(unix), allow(unused_mut))]
        let (mut file, opened_rw) =
            Self::open_for_portal(&resolved).map_err(|source| Error::Io {
                path: resolved.clone(),
                source,
            })?;
        let metadata = file.metadata().map_err(|source| Error::Io {
            path: resolved.clone(),
            source,
        })?;
        if !metadata.is_file() {
            return Err(Error::NotFile(path.to_owned()));
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        crate::persistence::regular_file::clear_nonblock(&file).map_err(|source| Error::Io {
            path: resolved.clone(),
            source,
        })?;
        let writable = {
            let base = opened_rw && !metadata.permissions().readonly();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                base && (metadata.permissions().mode() & 0o222 != 0)
            }
            #[cfg(not(unix))]
            {
                base
            }
        };
        if mode == OpenMode::ChooseApplication {
            return Ok(OpenedDocument {
                path: resolved,
                file,
                writable,
            });
        }
        if entry::is_desktop_file(path) || entry::is_desktop_file(&resolved) {
            return Err(Error::RequiresApplication(path.to_owned()));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 != 0 {
                let header = Self::read_header_and_rewind(&mut file, &resolved)?;
                let database = self
                    .mime
                    .clone()
                    .unwrap_or_else(|| Arc::new(MimeDatabase::from_xdg()));
                if database.requires_application(path, &resolved, &header) {
                    return Err(Error::RequiresApplication(path.to_owned()));
                }
            }
        }
        Ok(OpenedDocument {
            path: resolved,
            file,
            writable,
        })
    }

    /// Open `path` read-write when possible so XDG `OpenURI.OpenFile` can pass a writable
    /// document descriptor to sandboxed editors, falling back to read-only otherwise.
    fn open_for_portal(path: &Path) -> std::io::Result<(fs::File, bool)> {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            use rustix::{
                fs::{CWD, Mode, OFlags, openat},
                io::Errno,
            };
            let flags_rw = OFlags::RDWR | OFlags::CLOEXEC | OFlags::NONBLOCK;
            let flags_ro = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK;
            loop {
                match openat(CWD, path, flags_rw, Mode::empty()) {
                    Ok(fd) => return Ok((fs::File::from(fd), true)),
                    Err(Errno::INTR) => continue,
                    Err(
                        Errno::ACCESS | Errno::ROFS | Errno::TXTBSY | Errno::PERM | Errno::ISDIR,
                    ) => break,
                    Err(error) => return Err(error.into()),
                }
            }
            loop {
                match openat(CWD, path, flags_ro, Mode::empty()) {
                    Ok(fd) => return Ok((fs::File::from(fd), false)),
                    Err(Errno::INTR) => continue,
                    Err(error) => return Err(error.into()),
                }
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        {
            // std::fs::File::open sets O_CLOEXEC on Unix platforms.
            fs::File::open(path).map(|file| (file, false))
        }
    }

    /// # Errors
    /// Reports errors reading or rewinding the file header.
    #[cfg(unix)]
    fn read_header_and_rewind(file: &mut fs::File, path: &Path) -> Result<Vec<u8>, Error> {
        use std::io::{Read, Seek, SeekFrom};

        const HEADER_LIMIT: u64 = 8 * 1024;
        let mut header = Vec::new();
        file.by_ref()
            .take(HEADER_LIMIT)
            .read_to_end(&mut header)
            .and_then(|_| file.seek(SeekFrom::Start(0)))
            .map_err(|source| Error::Io {
                path: path.to_owned(),
                source,
            })?;
        Ok(header)
    }

    /// Open an external terminal at an existing local directory.
    ///
    /// `GDS_TERMINAL` is one executable path/name, never a shell command line. Its
    /// process receives the directory as cwd and inherits the application environment.
    /// Without that override, use `xdg-terminal-exec --dir=<directory>`; there is no
    /// guessed emulator-specific argument or hard-coded shell. This probes startup
    /// briefly (~200 ms) to report immediate launch failures, then detaches so
    /// non-daemonizing terminals do not block callers or task shutdown.
    ///
    /// # Errors
    /// Returns an error for an inaccessible/non-directory target, an empty override,
    /// a missing terminal launcher, or a launcher failing to start or exiting quickly
    /// with a non-success status. External stderr/stdout are included in failure context.
    pub async fn open_terminal(&self, directory: &Path) -> Result<(), Error> {
        self.open_terminal_with_override(directory, env::var_os("GDS_TERMINAL"))
            .await
    }

    async fn open_terminal_with_override(
        &self,
        directory: &Path,
        terminal_override: Option<OsString>,
    ) -> Result<(), Error> {
        if self.scope.token().is_cancelled() {
            return Err(Error::Io {
                path: directory.to_owned(),
                source: std::io::ErrorKind::Interrupted.into(),
            });
        }
        let dir_owned = directory.to_owned();
        let directory = match self
            .scope
            .spawn_blocking_named("Validate terminal directory", move || {
                let resolved = Self::resolve(&dir_owned)?;
                let metadata = fs::metadata(&resolved).map_err(|source| Error::Io {
                    path: resolved.clone(),
                    source,
                })?;
                if !metadata.is_dir() {
                    return Err(Error::NotDirectory(resolved));
                }
                Ok(resolved)
            })
            .await
        {
            Ok(result) => result?,
            Err(task_manager::Error::Closed(_)) => {
                return Err(Error::Io {
                    path: directory.to_owned(),
                    source: std::io::ErrorKind::Interrupted.into(),
                });
            }
            Err(source) => {
                return Err(Error::Io {
                    path: directory.to_owned(),
                    source: std::io::Error::other(source),
                });
            }
        };
        let mut command = build_terminal_command(terminal_override, &directory, None)?;
        // Do not leak GDS's own Nix/wrapper `LD_LIBRARY_PATH` into external terminal emulators or
        // their child shells (which may use a different glibc or FHS sandbox).
        command.env_remove("LD_LIBRARY_PATH");
        self.spawn_detached_probe(
            &mut command,
            &directory,
            "Reap detached external terminal",
            |program, dir, source| Error::TerminalLaunch {
                program,
                directory: dir,
                source,
            },
            |program, dir, status, stderr, stdout| Error::TerminalExit {
                program,
                directory: dir,
                status,
                stderr,
                stdout,
            },
            None,
        )
        .await
    }

    /// Launch an external command detached from the application lifecycle, optionally inside
    /// an external terminal emulator, forwarding extra environment pairs and Wayland activation
    /// tokens, and invoking `on_late_failure` if the detached child exits non-zero within
    /// [`LATE_CRASH_WATCH_WINDOW`] after detaching.
    ///
    /// # Errors
    /// Reports empty command lines, missing terminal launchers, immediate spawn errors, or
    /// fast non-zero exits within the startup probe window.
    pub async fn spawn_command_with_failure_handler(
        &self,
        argv: &[OsString],
        directory: &Path,
        terminal: bool,
        extra_env: &[(OsString, OsString)],
        activation_token: Option<&str>,
        on_late_failure: Option<LateFailureHandler>,
    ) -> Result<(), Error> {
        let Some((program, args)) = argv.split_first() else {
            return Err(entry::Error::InvalidExec {
                path: directory.to_owned(),
                detail: "empty Exec command".to_owned(),
            }
            .into());
        };
        let mut command = if terminal {
            build_terminal_command(
                env::var_os("GDS_TERMINAL"),
                directory,
                Some((program.as_os_str(), args)),
            )?
        } else {
            let mut command = Command::new(program);
            command.args(args);
            command
        };
        // Do not leak GDS's own Nix/wrapper `LD_LIBRARY_PATH` into external applications (e.g.
        // FHS-wrapped editors like Zed or system binaries built against a different glibc).
        // Callers can still opt in by passing `LD_LIBRARY_PATH` explicitly in `extra_env`.
        command.env_remove("LD_LIBRARY_PATH");
        for (key, value) in extra_env {
            command.env(key, value);
        }
        if let Some(token) = activation_token.filter(|token| !token.is_empty()) {
            command
                .env("XDG_ACTIVATION_TOKEN", token)
                .env("DESKTOP_STARTUP_ID", token);
        }
        self.spawn_detached_probe(
            &mut command,
            directory,
            "Reap detached desktop application",
            |program, dir, source| Error::ApplicationLaunch {
                program,
                directory: dir,
                source,
            },
            |program, dir, status, stderr, stdout| Error::ApplicationExit {
                program,
                directory: dir,
                status,
                stderr,
                stdout,
            },
            on_late_failure,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_detached_probe(
        &self,
        command: &mut Command,
        directory: &Path,
        reaper_name: &'static str,
        on_launch_err: impl Fn(OsString, PathBuf, std::io::Error) -> Error,
        on_exit_err: impl Fn(OsString, PathBuf, ExitStatus, String, String) -> Error + Send + 'static,
        on_late_failure: Option<LateFailureHandler>,
    ) -> Result<(), Error> {
        let program = command.as_std().get_program().to_owned();
        let launch_error = |source| on_launch_err(program.clone(), directory.to_owned(), source);
        if self.scope.token().is_cancelled() {
            return Err(launch_error(std::io::ErrorKind::Interrupted.into()));
        }
        command
            .current_dir(directory)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(false);
        #[cfg(unix)]
        command.process_group(0);

        let started = Instant::now();
        let mut child = command.spawn().map_err(&launch_error)?;
        let mut stdout = child.stdout.take();
        let mut stderr = child.stderr.take();
        let mut stdout_buf = Vec::new();
        let mut stderr_buf = Vec::new();

        let cancel = self.scope.token();
        let exit_status = watch_child_pipes(
            &mut child,
            &mut stdout,
            &mut stderr,
            &mut stdout_buf,
            &mut stderr_buf,
            Some(tokio::time::Instant::now() + TERMINAL_PROBE_WINDOW),
            Some(&cancel),
        )
        .await
        .map_err(&launch_error)?;

        if let Some(status) = exit_status {
            if status.success() {
                if stdout.is_some() || stderr.is_some() {
                    drop(self.scope.spawn_cancellable_named(reaper_name, async move {
                        let (_, _) =
                            tokio::join!(drain_to_discard(stdout), drain_to_discard(stderr));
                    }));
                }
                return Ok(());
            }
            let _ = tokio::time::timeout(POST_EXIT_DRAIN_WINDOW, async {
                let (_, _) = tokio::join!(
                    drain_tail_bounded(stdout, &mut stdout_buf, TERMINAL_OUTPUT_LIMIT),
                    drain_tail_bounded(stderr, &mut stderr_buf, TERMINAL_OUTPUT_LIMIT),
                );
            })
            .await;
            return Err(on_exit_err(
                program,
                directory.to_owned(),
                status,
                trim_lossy(&stderr_buf),
                trim_lossy(&stdout_buf),
            ));
        }

        let dir_owned = directory.to_owned();
        drop(self.scope.spawn_cancellable_named(reaper_name, async move {
            let late_status = watch_child_pipes(
                &mut child,
                &mut stdout,
                &mut stderr,
                &mut stdout_buf,
                &mut stderr_buf,
                None,
                None,
            )
            .await
            .ok()
            .flatten();

            if let Some(status) = late_status
                && !status.success()
            {
                let _ = tokio::time::timeout(POST_EXIT_DRAIN_WINDOW, async {
                    let (_, _) = tokio::join!(
                        drain_tail_bounded(stdout, &mut stdout_buf, TERMINAL_OUTPUT_LIMIT),
                        drain_tail_bounded(stderr, &mut stderr_buf, TERMINAL_OUTPUT_LIMIT),
                    );
                })
                .await;
                let err = on_exit_err(
                    program,
                    dir_owned,
                    status,
                    trim_lossy(&stderr_buf),
                    trim_lossy(&stdout_buf),
                );
                let message = err.to_string();
                tracing::warn!(%message, "Detached command exited with failure");
                if started.elapsed() <= LATE_CRASH_WATCH_WINDOW
                    && let Some(handler) = on_late_failure
                {
                    handler(message);
                }
            } else if stdout.is_some() || stderr.is_some() {
                let (_, _) = tokio::join!(drain_to_discard(stdout), drain_to_discard(stderr));
            }
        }));
        Ok(())
    }

    /// # Errors
    /// Preserves the filesystem error for an unavailable target or broken link.
    fn resolve(path: &Path) -> Result<PathBuf, Error> {
        fs::canonicalize(path).map_err(|source| Error::Io {
            path: path.to_owned(),
            source,
        })
    }
}

fn build_terminal_command(
    terminal_override: Option<OsString>,
    directory: &Path,
    exec: Option<(&OsStr, &[OsString])>,
) -> Result<Command, Error> {
    match terminal_override {
        Some(program) if program.is_empty() => Err(Error::EmptyTerminalCommand),
        Some(program) => {
            let mut command = Command::new(program);
            if let Some((target, args)) = exec {
                command.arg("-e").arg(target).args(args);
            }
            Ok(command)
        }
        None => {
            let mut dir_arg = OsString::from("--dir=");
            dir_arg.push(directory.as_os_str());
            let mut command = Command::new("xdg-terminal-exec");
            command.arg(dir_arg);
            if let Some((target, args)) = exec {
                command.arg("--").arg(target).args(args);
            }
            Ok(command)
        }
    }
}

async fn watch_child_pipes(
    child: &mut tokio::process::Child,
    stdout: &mut Option<tokio::process::ChildStdout>,
    stderr: &mut Option<tokio::process::ChildStderr>,
    stdout_buf: &mut Vec<u8>,
    stderr_buf: &mut Vec<u8>,
    deadline: Option<tokio::time::Instant>,
    cancel: Option<&tokio_util::sync::CancellationToken>,
) -> std::io::Result<Option<ExitStatus>> {
    let mut out_chunk = [0u8; PIPE_CHUNK_BYTES];
    let mut err_chunk = [0u8; PIPE_CHUNK_BYTES];
    let timer = async {
        match deadline {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    };
    let cancelled = async {
        match cancel {
            Some(token) => token.cancelled().await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(timer);
    tokio::pin!(cancelled);

    loop {
        tokio::select! {
            res = child.wait() => return res.map(Some),
            res = read_optional(stdout, &mut out_chunk), if stdout.is_some() => match res {
                Ok(n) if n > 0 => append_tail_bounded(stdout_buf, &out_chunk[..n], TERMINAL_OUTPUT_LIMIT),
                _ => *stdout = None,
            },
            res = read_optional(stderr, &mut err_chunk), if stderr.is_some() => match res {
                Ok(n) if n > 0 => append_tail_bounded(stderr_buf, &err_chunk[..n], TERMINAL_OUTPUT_LIMIT),
                _ => *stderr = None,
            },
            () = &mut timer => return Ok(None),
            () = &mut cancelled => return Ok(None),
        }
    }
}

async fn read_optional<R: AsyncRead + Unpin>(
    reader: &mut Option<R>,
    buf: &mut [u8],
) -> std::io::Result<usize> {
    reader
        .as_mut()
        .expect("select guard ensures pipe reader is Some")
        .read(buf)
        .await
}

fn append_tail_bounded(dest: &mut Vec<u8>, chunk: &[u8], limit: usize) {
    if chunk.len() >= limit {
        dest.clear();
        dest.extend_from_slice(&chunk[chunk.len() - limit..]);
        return;
    }
    let total = dest.len().saturating_add(chunk.len());
    if total > limit {
        dest.drain(..total - limit);
    }
    dest.extend_from_slice(chunk);
}

async fn drain_tail_bounded<R: AsyncRead + Unpin>(
    reader: Option<R>,
    dest: &mut Vec<u8>,
    limit: usize,
) {
    let Some(mut reader) = reader else {
        return;
    };
    let mut chunk = [0u8; PIPE_CHUNK_BYTES];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => append_tail_bounded(dest, &chunk[..n], limit),
        }
    }
}

async fn drain_to_discard<R: AsyncRead + Unpin>(reader: Option<R>) {
    let Some(mut reader) = reader else {
        return;
    };
    let mut chunk = [0u8; PIPE_CHUNK_BYTES];
    while matches!(reader.read(&mut chunk).await, Ok(n) if n > 0) {}
}

fn trim_lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_owned()
}

fn resolve_working_directory(explicit: Option<&Path>, resolved_entry_path: &Path) -> PathBuf {
    if let Some(dir) = explicit
        && dir.is_dir()
    {
        return dir.to_path_buf();
    }
    if let Some(parent) = resolved_entry_path.parent()
        && parent.is_dir()
    {
        return parent.to_path_buf();
    }
    directories::UserDirs::new()
        .map(|dirs| dirs.home_dir().to_path_buf())
        .or_else(|| env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("/"))
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
async fn activate_dbus_application(
    bus_name: &str,
    path: &Path,
    context: &OpenContext,
) -> Result<(), entry::Error> {
    use std::collections::HashMap;
    use zbus::{Connection, Proxy, zvariant::Value};

    let dbus_err = |detail: String| entry::Error::DbusActivation {
        path: path.to_owned(),
        bus_name: bus_name.to_owned(),
        detail,
    };
    let connection = Connection::session()
        .await
        .map_err(|error| dbus_err(error.to_string()))?;
    let object_path = super::file_manager::application_object_path(bus_name)
        .map_err(|error| dbus_err(error.to_string()))?;
    let proxy = Proxy::new(
        &connection,
        bus_name,
        object_path.as_str(),
        "org.freedesktop.Application",
    )
    .await
    .map_err(|error| dbus_err(error.to_string()))?;
    let mut platform_data: HashMap<&str, Value<'_>> = HashMap::new();
    if let Some(token) = context
        .activation_token
        .as_deref()
        .filter(|token| !token.is_empty())
    {
        platform_data.insert("desktop-startup-id", Value::from(token));
        platform_data.insert("activation-token", Value::from(token));
    }
    let (): () = proxy
        .call("Activate", &(platform_data,))
        .await
        .map_err(|error| dbus_err(error.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests;
