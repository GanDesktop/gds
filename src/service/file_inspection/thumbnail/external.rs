//! FreeDesktop `.thumbnailer` discovery and execution with optional Bubblewrap (`bwrap`) sandboxing.
//!
//! On Linux, Bubblewrap (`bwrap`) sandboxing is recommended and enabled by default. Users can
//! explicitly opt out of sandboxing (or run on non-Linux Unix platforms such as FreeBSD); even
//! unsandboxed execution avoids shells (`execve` only), isolates each helper in its own process
//! group for reliable timeout/cancellation cleanup, caps concurrency, and bounds PNG decoding.

mod discovery;
mod exec;
mod runner;
mod sandbox;
#[cfg(test)]
mod tests;

#[cfg(all(test, unix))]
use std::ffi::OsStr;
use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};
#[cfg(test)]
use std::{ffi::OsString, io};

use image::RgbaImage;
use md5::{Digest, Md5};
use tokio_util::sync::CancellationToken;

use super::{Error, Target};

pub use runner::ExternalSemaphore;

#[cfg(all(test, unix))]
use discovery::resolve_thumbnailer_dirs;
use discovery::{count_unique_mimes, discover_thumbnailers, xdg_thumbnailer_dirs};
#[cfg(test)]
use exec::{expand_exec_argv, parse_exec_argv};
use runner::run_thumbnailer;
#[cfg(all(test, unix))]
use sandbox::build_bwrap_thumbnailer_args;
use sandbox::{probe_bwrap, probe_bwrap_in};

/// Generic MIME supertypes that must never match an external thumbnailer via ancestor fallback.
const IGNORED_ANCESTOR_MIMES: &[&str] = &[
    "application/octet-stream",
    "text/plain",
    "application/x-zerosize",
];

/// Metadata describing one discovered FreeDesktop `.thumbnailer` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbnailerInfo {
    pub id: String,
    pub path: PathBuf,
    pub executable: PathBuf,
    pub mime_types: Vec<String>,
    pub user_override: bool,
}

/// Execution isolation mode for external FreeDesktop `.thumbnailer` helpers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SandboxMode {
    /// Isolate each helper inside a verified Bubblewrap (`bwrap`) sandbox (recommended on Linux).
    Bwrap(PathBuf),
    /// Execute helpers directly without mount/network sandboxing (explicit user opt-out or non-Linux).
    Unsandboxed,
}

/// Reason why the Bubblewrap (`bwrap`) sandbox cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SandboxError {
    UnsupportedPlatform,
    NotFound(PathBuf),
    NotExecutable(PathBuf),
    ProbeFailed(String),
}

/// Combined result of probing `bwrap` and scanning XDG `.thumbnailer` directories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalProbeReport {
    pub discovered: Vec<ThumbnailerInfo>,
    pub mime_count: usize,
    pub sandbox: Result<PathBuf, SandboxError>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ThumbnailerSpec {
    info: ThumbnailerInfo,
    exec_argv: Vec<String>,
}

/// Scope of external thumbnailer candidates considered for lookup, fingerprinting, or execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CandidateFilter {
    All,
    UserOverridesOnly,
}

impl CandidateFilter {
    const fn matches(self, user_override: bool) -> bool {
        match self {
            Self::All => true,
            Self::UserOverridesOnly => user_override,
        }
    }

    const fn fingerprint_tag(self) -> u8 {
        match self {
            Self::All => 0,
            Self::UserOverridesOnly => 1,
        }
    }
}

/// Discovered FreeDesktop `.thumbnailer` registry paired with its execution sandbox mode.
///
/// Sandboxed instances (`SandboxMode::Bwrap`) require passing a live `bwrap` probe (except in
/// unit tests). Unsandboxed instances are only constructed when the caller explicitly opts out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalThumbnailers {
    quota: Arc<ExternalSemaphore>,
    sandbox: SandboxMode,
    entries: Arc<[ThumbnailerSpec]>,
    by_mime: Arc<HashMap<String, Vec<usize>>>,
    mime_count: usize,
}

impl ExternalThumbnailers {
    /// Whether Bubblewrap (`bwrap`) sandboxing is supported on the current target OS.
    pub const BWRAP_SUPPORTED: bool = cfg!(target_os = "linux");

    /// Probes Bubblewrap (`bwrap`) availability and scans XDG `.thumbnailer` directories.
    pub async fn probe_report(
        bwrap_override: Option<&Path>,
        cancel: &CancellationToken,
    ) -> ExternalProbeReport {
        let discovered_specs = discover_thumbnailers(&xdg_thumbnailer_dirs());
        let mime_count = count_unique_mimes(&discovered_specs);
        let discovered: Vec<ThumbnailerInfo> =
            discovered_specs.into_iter().map(|spec| spec.info).collect();
        let sandbox = probe_bwrap(bwrap_override, cancel).await;
        ExternalProbeReport {
            discovered,
            mime_count,
            sandbox,
        }
    }

    /// Probes Bubblewrap (`bwrap`) availability and scans XDG `.thumbnailer` directories on
    /// `tasks`'s blocking pool so Tokio worker threads never block on filesystem or `$PATH` scans.
    pub async fn probe_report_in(
        tasks: &crate::service::task_manager::Scope,
        bwrap_override: Option<&Path>,
        cancel: &CancellationToken,
    ) -> ExternalProbeReport {
        let discover_task = tasks.spawn_blocking_named("Discover external thumbnailers", || {
            discover_thumbnailers(&xdg_thumbnailer_dirs())
        });
        let discovered_specs = match await_cancel(cancel, discover_task).await {
            Some(Ok(specs)) => specs,
            Some(Err(_)) | None => Vec::new(),
        };
        let mime_count = count_unique_mimes(&discovered_specs);
        let discovered: Vec<ThumbnailerInfo> =
            discovered_specs.into_iter().map(|spec| spec.info).collect();
        let sandbox = probe_bwrap_in(tasks, bwrap_override, cancel).await;
        ExternalProbeReport {
            discovered,
            mime_count,
            sandbox,
        }
    }

    /// Loads discovered `.thumbnailer` entries in the requested sandbox mode.
    ///
    /// When `use_bwrap` is `true`, verifies a live `bwrap` sandbox first and refuses to fall back
    /// to unsandboxed execution on failure.
    ///
    /// # Errors
    /// Reports missing, non-executable, unsupported, or non-functional `bwrap` sandboxes when
    /// `use_bwrap` is `true`.
    pub async fn load(
        quota: Arc<ExternalSemaphore>,
        use_bwrap: bool,
        bwrap_override: Option<&Path>,
        cancel: &CancellationToken,
    ) -> Result<Self, SandboxError> {
        let specs = discover_thumbnailers(&xdg_thumbnailer_dirs());
        let sandbox = if use_bwrap {
            SandboxMode::Bwrap(probe_bwrap(bwrap_override, cancel).await?)
        } else {
            SandboxMode::Unsandboxed
        };
        Ok(Self::from_parts(quota, sandbox, specs))
    }

    /// Loads discovered `.thumbnailer` entries in the requested sandbox mode, running XDG
    /// directory and `$PATH` scans on `tasks`'s blocking pool.
    ///
    /// When `use_bwrap` is `true`, verifies a live `bwrap` sandbox first and refuses to fall back
    /// to unsandboxed execution on failure.
    ///
    /// # Errors
    /// Reports missing, non-executable, unsupported, or non-functional `bwrap` sandboxes when
    /// `use_bwrap` is `true`.
    pub async fn load_in(
        tasks: &crate::service::task_manager::Scope,
        quota: Arc<ExternalSemaphore>,
        use_bwrap: bool,
        bwrap_override: Option<&Path>,
        cancel: &CancellationToken,
    ) -> Result<Self, SandboxError> {
        let discover_task = tasks.spawn_blocking_named("Discover external thumbnailers", || {
            discover_thumbnailers(&xdg_thumbnailer_dirs())
        });
        let specs = match await_cancel(cancel, discover_task).await {
            Some(Ok(specs)) => specs,
            Some(Err(_)) | None => Vec::new(),
        };
        let sandbox = if use_bwrap {
            SandboxMode::Bwrap(probe_bwrap_in(tasks, bwrap_override, cancel).await?)
        } else {
            SandboxMode::Unsandboxed
        };
        Ok(Self::from_parts(quota, sandbox, specs))
    }

    fn from_parts(
        quota: Arc<ExternalSemaphore>,
        sandbox: SandboxMode,
        specs: Vec<ThumbnailerSpec>,
    ) -> Self {
        let mut by_mime: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, spec) in specs.iter().enumerate() {
            for mime in &spec.info.mime_types {
                let list = by_mime.entry(mime.clone()).or_default();
                if !list.contains(&index) {
                    list.push(index);
                }
            }
        }
        let mime_count = by_mime.len();
        Self {
            quota,
            sandbox,
            entries: Arc::from(specs),
            by_mime: Arc::new(by_mime),
            mime_count,
        }
    }

    #[cfg(test)]
    pub(crate) fn from_specs_for_test(
        sandbox: SandboxMode,
        id: &str,
        executable: PathBuf,
        exec_argv: Vec<String>,
        mime_types: Vec<String>,
        user_override: bool,
    ) -> Self {
        let spec = ThumbnailerSpec {
            info: ThumbnailerInfo {
                id: id.to_owned(),
                path: PathBuf::from(format!("/test/{id}.thumbnailer")),
                executable,
                mime_types,
                user_override,
            },
            exec_argv,
        };
        Self::from_parts(Arc::default(), sandbox, vec![spec])
    }

    pub fn sandbox_mode(&self) -> &SandboxMode {
        &self.sandbox
    }

    pub fn bwrap_path(&self) -> Option<&Path> {
        match &self.sandbox {
            SandboxMode::Bwrap(path) => Some(path.as_path()),
            SandboxMode::Unsandboxed => None,
        }
    }

    pub fn is_sandboxed(&self) -> bool {
        matches!(self.sandbox, SandboxMode::Bwrap(_))
    }

    pub fn entries(&self) -> Vec<ThumbnailerInfo> {
        self.entries.iter().map(|spec| spec.info.clone()).collect()
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn mime_count(&self) -> usize {
        self.mime_count
    }

    pub fn has_match(&self, mime: Option<&str>, ancestors: &[Arc<str>]) -> bool {
        self.has_matching_entry(mime, ancestors, CandidateFilter::All)
    }

    pub fn has_user_override(&self, mime: Option<&str>, ancestors: &[Arc<str>]) -> bool {
        self.has_matching_entry(mime, ancestors, CandidateFilter::UserOverridesOnly)
    }

    fn has_matching_entry(
        &self,
        mime: Option<&str>,
        ancestors: &[Arc<str>],
        filter: CandidateFilter,
    ) -> bool {
        let Some(mime) = mime else {
            return false;
        };
        let matches_key = |key: &str| {
            let normalized = normalize_mime_key(key);
            self.by_mime
                .get(normalized.as_ref())
                .is_some_and(|indices| {
                    indices
                        .iter()
                        .any(|&idx| filter.matches(self.entries[idx].info.user_override))
                })
        };
        if matches_key(mime) {
            return true;
        }
        for ancestor in ancestors {
            let normalized = normalize_mime_key(ancestor);
            if IGNORED_ANCESTOR_MIMES.contains(&normalized.as_ref()) {
                continue;
            }
            if self
                .by_mime
                .get(normalized.as_ref())
                .is_some_and(|indices| {
                    indices
                        .iter()
                        .any(|&idx| filter.matches(self.entries[idx].info.user_override))
                })
            {
                return true;
            }
        }
        false
    }

    fn matching_indices(
        &self,
        mime: Option<&str>,
        ancestors: &[Arc<str>],
        filter: CandidateFilter,
    ) -> Vec<usize> {
        let Some(mime) = mime else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut push_for = |key: &str| {
            let normalized = normalize_mime_key(key);
            if let Some(indices) = self.by_mime.get(normalized.as_ref()) {
                for &idx in indices {
                    if !filter.matches(self.entries[idx].info.user_override) {
                        continue;
                    }
                    if !out.contains(&idx) {
                        out.push(idx);
                    }
                }
            }
        };
        push_for(mime);
        for ancestor in ancestors {
            let normalized = normalize_mime_key(ancestor);
            if IGNORED_ANCESTOR_MIMES.contains(&normalized.as_ref()) {
                continue;
            }
            push_for(normalized.as_ref());
        }
        out
    }

    pub(super) fn write_fingerprint(
        &self,
        hasher: &mut Md5,
        mime: Option<&str>,
        ancestors: &[Arc<str>],
        filter: CandidateFilter,
    ) {
        match &self.sandbox {
            SandboxMode::Bwrap(bwrap) => {
                hash_str(hasher, "bwrap");
                hash_path_stamp(hasher, bwrap);
            }
            SandboxMode::Unsandboxed => {
                hash_str(hasher, "unsandboxed");
            }
        }
        hasher.update([filter.fingerprint_tag()]);
        let candidates = self.matching_indices(mime, ancestors, filter);
        hasher.update((candidates.len() as u64).to_le_bytes());
        for idx in candidates {
            let spec = &self.entries[idx];
            hash_str(hasher, &spec.info.id);
            hasher.update([u8::from(spec.info.user_override)]);
            hash_path_stamp(hasher, &spec.info.path);
            hash_path_stamp(hasher, &spec.info.executable);
            hasher.update((spec.exec_argv.len() as u64).to_le_bytes());
            for arg in &spec.exec_argv {
                hash_str(hasher, arg);
            }
        }
    }

    /// Execute matching external thumbnailer(s) and decode the bounded PNG output.
    ///
    /// # Errors
    /// Reports sandbox unavailability, timeout, cancellation, or thumbnailer decoding failures.
    pub(super) fn generate(
        &self,
        target: Target<'_>,
        timeout: Duration,
        cancel: &CancellationToken,
        filter: CandidateFilter,
    ) -> Result<RgbaImage, Error> {
        if cancel.is_cancelled() {
            return Err(Error::Io(std::io::ErrorKind::Interrupted.into()));
        }
        let candidates = self.matching_indices(target.mime, target.mime_ancestors, filter);
        if candidates.is_empty() {
            return Err(Error::NoCover);
        }

        let _permit = self.quota.acquire(cancel)?;
        let timeout = timeout.max(Duration::from_secs(1));
        let mut last_error: Option<Error> = None;
        let mut unavailable_error: Option<Error> = None;

        for idx in candidates {
            if cancel.is_cancelled() {
                return Err(Error::Io(std::io::ErrorKind::Interrupted.into()));
            }
            let spec = &self.entries[idx];
            match run_thumbnailer(&self.sandbox, spec, target.path, timeout, cancel) {
                Ok(image) => return Ok(image),
                Err(
                    err @ (Error::SandboxUnavailable
                    | Error::ExternalTimeout
                    | Error::TooLarge
                    | Error::Io(_)),
                ) => {
                    if !cancel.is_cancelled() {
                        tracing::warn!(
                            thumbnailer = %spec.info.id,
                            path = %target.path.display(),
                            timeout_secs = timeout.as_secs(),
                            %err,
                            "external thumbnailer aborted"
                        );
                    }
                    return Err(err);
                }
                Err(err @ Error::ExternalToolUnavailable(_)) => {
                    tracing::warn!(
                        thumbnailer = %spec.info.id,
                        path = %target.path.display(),
                        %err,
                        "external thumbnailer candidate unavailable"
                    );
                    unavailable_error = Some(err);
                }
                Err(err) => {
                    tracing::debug!(
                        thumbnailer = %spec.info.id,
                        path = %target.path.display(),
                        %err,
                        "external thumbnailer candidate failed"
                    );
                    last_error = Some(err);
                }
            }
        }

        // Prefer surfacing an environment/tool failure over a content failure so a
        // missing fallback helper never causes a permanent on-disk failure marker.
        Err(unavailable_error.or(last_error).unwrap_or(Error::NoCover))
    }
}

fn normalize_mime_key(key: &str) -> Cow<'_, str> {
    let trimmed = key.trim();
    if trimmed.bytes().all(|byte| !byte.is_ascii_uppercase()) {
        Cow::Borrowed(trimmed)
    } else {
        Cow::Owned(trimmed.to_ascii_lowercase())
    }
}

fn hash_bytes(hasher: &mut Md5, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

fn hash_str(hasher: &mut Md5, value: &str) {
    hash_bytes(hasher, value.as_bytes());
}

fn hash_path_stamp(hasher: &mut Md5, path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        hash_bytes(hasher, path.as_os_str().as_bytes());
    }
    #[cfg(not(unix))]
    {
        hash_str(hasher, &path.to_string_lossy());
    }
    match fs::metadata(path) {
        Ok(meta) => {
            hasher.update([1u8]);
            hasher.update(meta.len().to_le_bytes());
            if let Ok(modified) = meta.modified() {
                let nanos: i128 = match modified.duration_since(UNIX_EPOCH) {
                    Ok(duration) => duration.as_nanos() as i128,
                    Err(error) => -(error.duration().as_nanos() as i128),
                };
                hasher.update([1u8]);
                hasher.update(nanos.to_le_bytes());
            } else {
                hasher.update([0u8]);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt as _;
                hasher.update(meta.dev().to_le_bytes());
                hasher.update(meta.ino().to_le_bytes());
                hasher.update(meta.mode().to_le_bytes());
            }
        }
        Err(_) => {
            hasher.update([0u8]);
        }
    }
}

async fn await_cancel<F: std::future::Future>(
    cancel: &CancellationToken,
    fut: F,
) -> Option<F::Output> {
    if cancel.is_cancelled() {
        return None;
    }
    enum WaitEvent<T> {
        Cancelled,
        Ready(T),
    }
    let event = tokio::select! {
        biased;
        () = cancel.cancelled() => WaitEvent::Cancelled,
        output = fut => WaitEvent::Ready(output),
    };
    match event {
        WaitEvent::Cancelled => None,
        WaitEvent::Ready(output) => Some(output),
    }
}
