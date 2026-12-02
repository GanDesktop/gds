//! Bubblewrap (`bwrap`) availability probing and isolated sandbox argument construction.

#[cfg(target_os = "linux")]
use std::time::Duration;
use std::{
    collections::HashSet,
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

use tokio_util::sync::CancellationToken;

#[cfg(target_os = "linux")]
use super::await_cancel;
#[cfg(target_os = "linux")]
use super::exec::{find_in_path, is_executable_file};
use super::{
    super::{Error, cache},
    SandboxError, ThumbnailerSpec,
    exec::expand_exec_argv,
};

#[cfg(target_os = "linux")]
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);

/// Read-only host roots exposed inside the `bwrap` sandbox via `--ro-bind-try`.
/// Covers both FHS Linux distributions and NixOS (`/nix/store`, `/etc/static`, `/etc/profiles`).
const SANDBOX_RO_ROOTS: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/lib32",
    "/nix/store",
    "/nix/var/nix/profiles",
    "/run/current-system/sw",
    "/etc/profiles",
    "/etc/static",
    "/etc/fonts",
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/etc/alternatives",
    "/etc/ssl",
    "/etc/xdg",
];

#[cfg(not(target_os = "linux"))]
pub(super) async fn probe_bwrap(
    _bwrap_override: Option<&Path>,
    _cancel: &CancellationToken,
) -> Result<PathBuf, SandboxError> {
    Err(SandboxError::UnsupportedPlatform)
}

#[cfg(not(target_os = "linux"))]
pub(super) async fn probe_bwrap_in(
    _tasks: &crate::service::task_manager::Scope,
    _bwrap_override: Option<&Path>,
    _cancel: &CancellationToken,
) -> Result<PathBuf, SandboxError> {
    Err(SandboxError::UnsupportedPlatform)
}

#[cfg(target_os = "linux")]
pub(super) async fn probe_bwrap(
    bwrap_override: Option<&Path>,
    cancel: &CancellationToken,
) -> Result<PathBuf, SandboxError> {
    let bwrap = resolve_bwrap(bwrap_override)?;
    run_bwrap_probe(&bwrap, cancel).await
}

#[cfg(target_os = "linux")]
pub(super) async fn probe_bwrap_in(
    tasks: &crate::service::task_manager::Scope,
    bwrap_override: Option<&Path>,
    cancel: &CancellationToken,
) -> Result<PathBuf, SandboxError> {
    let override_owned = bwrap_override.map(Path::to_path_buf);
    let resolve_task = tasks.spawn_blocking_named("Resolve bwrap executable", move || {
        resolve_bwrap(override_owned.as_deref())
    });
    let bwrap = match await_cancel(cancel, resolve_task).await {
        Some(Ok(result)) => result?,
        Some(Err(err)) => return Err(SandboxError::ProbeFailed(err.to_string())),
        None => return Err(SandboxError::ProbeFailed("cancelled".to_owned())),
    };
    run_bwrap_probe(&bwrap, cancel).await
}

#[cfg(target_os = "linux")]
async fn run_bwrap_probe(
    bwrap: &Path,
    cancel: &CancellationToken,
) -> Result<PathBuf, SandboxError> {
    let mut cmd = tokio::process::Command::new(bwrap);
    cmd.env_remove("LD_LIBRARY_PATH");
    for arg in build_bwrap_probe_args(bwrap) {
        cmd.arg(arg);
    }
    let output = crate::service::task_manager::process::output(&mut cmd, cancel, PROBE_TIMEOUT)
        .await
        .map_err(|err| SandboxError::ProbeFailed(err.to_string()))?;
    if output.status.success() {
        Ok(bwrap.to_path_buf())
    } else {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let detail = if detail.is_empty() {
            format!("exit status {}", output.status)
        } else {
            detail
        };
        Err(SandboxError::ProbeFailed(detail))
    }
}

#[cfg(target_os = "linux")]
fn resolve_bwrap(bwrap_override: Option<&Path>) -> Result<PathBuf, SandboxError> {
    if let Some(custom) = bwrap_override.filter(|path| !path.as_os_str().is_empty()) {
        return check_explicit_executable(custom);
    }
    find_in_path("bwrap").ok_or_else(|| SandboxError::NotFound(PathBuf::from("bwrap")))
}

#[cfg(target_os = "linux")]
fn check_explicit_executable(path: &Path) -> Result<PathBuf, SandboxError> {
    if path.components().count() == 1 && !path.is_absolute() {
        return find_in_path(path).ok_or_else(|| SandboxError::NotFound(path.to_path_buf()));
    }
    if !path.exists() {
        return Err(SandboxError::NotFound(path.to_path_buf()));
    }
    if !is_executable_file(path) {
        return Err(SandboxError::NotExecutable(path.to_path_buf()));
    }
    Ok(path.to_path_buf())
}

fn is_under_sandbox_roots(path: &Path) -> bool {
    SANDBOX_RO_ROOTS
        .iter()
        .any(|root| path.starts_with(Path::new(root)))
}

fn safe_sandbox_path(extra_exec: &Path) -> OsString {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut push = |dir: PathBuf| {
        if !dir.as_os_str().is_empty() && seen.insert(dir.clone()) {
            dirs.push(dir);
        }
    };

    if let Some(parent) = extra_exec.parent() {
        push(parent.to_path_buf());
    }
    if let Some(host_path) = env::var_os("PATH") {
        for dir in env::split_paths(&host_path) {
            if is_under_sandbox_roots(&dir) {
                push(dir);
            }
        }
    }
    for fallback in [
        "/run/current-system/sw/bin",
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
    ] {
        let path = PathBuf::from(fallback);
        if path.exists() {
            push(path);
        }
    }
    env::join_paths(dirs).unwrap_or_else(|_| OsString::from("/usr/bin:/bin"))
}

fn sanitized_sandbox_filename(path: &Path) -> OsString {
    let Some(name) = path.file_name() else {
        return OsString::from("input");
    };
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let bytes = name.as_bytes();
        if bytes.is_empty()
            || bytes == b"."
            || bytes == b".."
            || bytes.contains(&b'/')
            || bytes.contains(&0)
        {
            return OsString::from("input");
        }
        name.to_os_string()
    }
    #[cfg(not(unix))]
    {
        let text = name.to_string_lossy();
        if text.is_empty()
            || text == "."
            || text == ".."
            || text.contains('/')
            || text.contains('\\')
        {
            OsString::from("input")
        } else {
            name.to_os_string()
        }
    }
}

#[cfg(target_os = "linux")]
fn build_bwrap_probe_args(bwrap: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "--unshare-all".into(),
        "--die-with-parent".into(),
        "--new-session".into(),
        "--clearenv".into(),
        "--proc".into(),
        "/proc".into(),
        "--dev".into(),
        "/dev".into(),
        "--tmpfs".into(),
        "/tmp".into(),
    ];
    for root in SANDBOX_RO_ROOTS {
        args.push("--ro-bind-try".into());
        args.push(OsString::from(root));
        args.push(OsString::from(root));
    }
    if !is_under_sandbox_roots(bwrap) {
        args.push("--ro-bind".into());
        args.push(bwrap.as_os_str().to_os_string());
        args.push(bwrap.as_os_str().to_os_string());
    }
    args.push("--chdir".into());
    args.push("/tmp".into());
    args.push("--".into());
    args.push(bwrap.as_os_str().to_os_string());
    args.push("--version".into());
    args
}

pub(super) fn build_bwrap_thumbnailer_args(
    spec: &ThumbnailerSpec,
    host_input: &Path,
    host_out_dir: &Path,
    size: u32,
) -> Result<Vec<OsString>, Error> {
    let sandbox_name = sanitized_sandbox_filename(host_input);
    let sandbox_input = PathBuf::from("/tmp/gds-in").join(&sandbox_name);
    let sandbox_output = PathBuf::from("/tmp/gds-out/thumb.png");
    let sandbox_input_uri = cache::file_uri(&sandbox_input).map_err(|err| {
        Error::ExternalToolUnavailable(format!("invalid sandbox input URI: {err}"))
    })?;
    let lang = env::var("LANG")
        .ok()
        .filter(|value| value.to_ascii_lowercase().contains("utf"))
        .unwrap_or_else(|| "C.UTF-8".to_owned());

    let mut args: Vec<OsString> = vec![
        "--unshare-all".into(),
        "--die-with-parent".into(),
        "--new-session".into(),
        "--clearenv".into(),
        "--setenv".into(),
        "PATH".into(),
        safe_sandbox_path(&spec.info.executable),
        "--setenv".into(),
        "HOME".into(),
        "/tmp".into(),
        "--setenv".into(),
        "TMPDIR".into(),
        "/tmp".into(),
        "--setenv".into(),
        "XDG_CACHE_HOME".into(),
        "/tmp/cache".into(),
        "--setenv".into(),
        "XDG_RUNTIME_DIR".into(),
        "/tmp/runtime".into(),
        "--setenv".into(),
        "LANG".into(),
        lang.into(),
        "--proc".into(),
        "/proc".into(),
        "--dev".into(),
        "/dev".into(),
        "--tmpfs".into(),
        "/tmp".into(),
        "--dir".into(),
        "/tmp/gds-in".into(),
        "--dir".into(),
        "/tmp/gds-out".into(),
        "--dir".into(),
        "/tmp/cache".into(),
        "--dir".into(),
        "/tmp/runtime".into(),
    ];

    if Path::new("/etc/fonts").exists() {
        args.push("--setenv".into());
        args.push("FONTCONFIG_PATH".into());
        args.push("/etc/fonts".into());
    }

    for root in SANDBOX_RO_ROOTS {
        args.push("--ro-bind-try".into());
        args.push(OsString::from(root));
        args.push(OsString::from(root));
    }
    if !is_under_sandbox_roots(&spec.info.executable) {
        args.push("--ro-bind".into());
        args.push(spec.info.executable.as_os_str().to_os_string());
        args.push(spec.info.executable.as_os_str().to_os_string());
    }

    args.push("--ro-bind".into());
    args.push(host_input.as_os_str().to_os_string());
    args.push(sandbox_input.as_os_str().to_os_string());

    args.push("--bind".into());
    args.push(host_out_dir.as_os_str().to_os_string());
    args.push("/tmp/gds-out".into());

    args.push("--chdir".into());
    args.push("/tmp".into());
    args.push("--".into());

    args.extend(expand_exec_argv(
        &spec.exec_argv,
        &spec.info.executable,
        &sandbox_input,
        &sandbox_input_uri,
        &sandbox_output,
        size,
    ));
    Ok(args)
}
