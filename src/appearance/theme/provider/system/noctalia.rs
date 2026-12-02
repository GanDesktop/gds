//! Provision and decode palettes rendered by Noctalia v5's template engine.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use directories::BaseDirs;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use zgui::canvas::zgui_color::Color;

use super::super::{Loaded, color::hex_color};
use super::material::{self, Parsed};
use crate::{
    appearance::theme::{Error, ModePreference, TerminalColors},
    persistence::regular_file::{self, SymlinkPolicy},
};

pub(super) const TEMPLATE: &str = include_str!("noctalia/assets/gds.json");
const SCHEMA_VERSION: u64 = 1;
const PROVIDER_NAME: &str = "Noctalia";
const MAX_NOCTALIA_EXPORT_BYTES: u64 = 2 * 1024 * 1024;
#[cfg(unix)]
const MAX_IPC_RESPONSE_BYTES: u64 = 64 * 1024;
const MANAGED_HEADER: &str =
    "# Automatically managed by GDS. Remove this comment to keep custom edits.\n";

#[cfg(unix)]
const IPC_TIMEOUT: Duration = Duration::from_millis(250);
#[cfg(unix)]
const RENDER_WAIT_BUDGET: Duration = Duration::from_millis(750);
#[cfg(unix)]
const RENDER_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[cfg(any(unix, test))]
pub(super) struct Environment<'a> {
    pub cache_dir: &'a Path,
    pub config_dir: PathBuf,
    pub socket: &'a Path,
}

#[derive(Serialize)]
struct ManagedConfig<'a> {
    theme: ManagedTheme<'a>,
}

#[derive(Serialize)]
struct ManagedTheme<'a> {
    templates: ManagedTemplates<'a>,
}

#[derive(Serialize)]
struct ManagedTemplates<'a> {
    user: ManagedUsers<'a>,
}

#[derive(Serialize)]
struct ManagedUsers<'a> {
    gds: UserTemplate<'a>,
}

#[derive(Serialize)]
struct UserTemplate<'a> {
    input_path: &'a str,
    output_path: &'a str,
}

#[derive(Deserialize)]
struct Export {
    #[serde(default)]
    mode: Option<serde_json::Value>,
    colors: HashMap<String, HashMap<String, String>>,
    #[serde(flatten)]
    extensions: HashMap<String, serde_json::Value>,
}

pub(super) fn output_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join("gds/theme/noctalia.json")
}

#[cfg(unix)]
fn config_dir(dirs: &BaseDirs) -> PathBuf {
    if let Some(root) = std::env::var_os("NOCTALIA_CONFIG_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(root).join("noctalia");
    }
    dirs.config_dir().join("noctalia")
}

#[cfg(any(unix, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyncOutcome {
    Unchanged,
    Updated,
    SkippedUserManaged,
}

#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
enum WaitOutcome {
    Ready(Vec<u8>),
    TimedOut,
}

/// Ensure GDS's bundled Noctalia template is registered and load the rendered palette.
///
/// # Errors
/// Propagates cancellation, template/config/IPC failures, missing rendered exports, or invalid
/// Noctalia palette payloads.
#[cfg(unix)]
pub(super) fn load_cancellable(
    dirs: &BaseDirs,
    socket: &Path,
    preference: ModePreference,
    cancel: Option<&CancellationToken>,
) -> Result<Loaded, Error> {
    load_with_cancel(
        &Environment {
            cache_dir: dirs.cache_dir(),
            config_dir: config_dir(dirs),
            socket,
        },
        preference,
        cancel,
    )
}

#[cfg(test)]
pub(super) fn load_with(
    env: &Environment<'_>,
    preference: ModePreference,
) -> Result<Loaded, Error> {
    load_with_cancel(env, preference, None)
}

#[cfg(any(unix, test))]
pub(super) fn load_with_cancel(
    env: &Environment<'_>,
    preference: ModePreference,
    cancel: Option<&CancellationToken>,
) -> Result<Loaded, Error> {
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err(Error::Cancelled);
    }

    let output = output_path(env.cache_dir);
    let template = env.cache_dir.join("gds/theme/noctalia-template.json");
    let config = env.config_dir.join("gds.toml");

    let mut stage_error: Option<Error> = None;
    let template_changed = match sync_template(&template) {
        Ok(SyncOutcome::Updated) => true,
        Ok(SyncOutcome::Unchanged | SyncOutcome::SkippedUserManaged) => false,
        Err(error) => {
            tracing::warn!(%error, "failed to sync Noctalia theme template");
            stage_error = Some(error);
            false
        }
    };
    let config_changed = match sync_config(&config, &template, &output) {
        Ok(SyncOutcome::Updated) => true,
        Ok(SyncOutcome::Unchanged | SyncOutcome::SkippedUserManaged) => false,
        Err(error) => {
            tracing::warn!(%error, "failed to sync Noctalia theme config");
            if stage_error.is_none() {
                stage_error = Some(error);
            }
            false
        }
    };
    let output_missing = !output.is_file();

    #[cfg(unix)]
    let (render_queued, ipc_error) = if config_changed || template_changed || output_missing {
        let mut first_ipc_error = None;
        if config_changed && let Err(error) = send_ipc(env.socket, "config-reload") {
            tracing::warn!(%error, "Noctalia config-reload IPC failed");
            first_ipc_error = Some(error);
        }
        match send_ipc(env.socket, "templates-apply") {
            Ok(()) => (true, first_ipc_error),
            Err(error) => {
                tracing::warn!(%error, "Noctalia templates-apply IPC failed");
                (false, first_ipc_error.or(Some(error)))
            }
        }
    } else {
        (false, None)
    };

    #[cfg(not(unix))]
    let ipc_error: Option<Error> = {
        let _ = (config_changed, template_changed, output_missing, env.socket);
        None
    };

    #[cfg(unix)]
    let waited_bytes = if output_missing && render_queued {
        match wait_for_file(&output, None, cancel)? {
            WaitOutcome::Ready(bytes) => Some(bytes),
            WaitOutcome::TimedOut => None,
        }
    } else {
        None
    };

    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err(Error::Cancelled);
    }

    #[cfg(unix)]
    let first_bytes = match waited_bytes {
        Some(bytes) => Ok(bytes),
        None => read_export(&output),
    };
    #[cfg(not(unix))]
    let first_bytes = read_export(&output);

    let (first_snapshot, initial) = match first_bytes {
        Ok(bytes) => {
            let parsed = parse_bytes(&bytes, &output, preference);
            (Some(bytes), parsed)
        }
        Err(error) => (None, Err(error)),
    };

    match initial {
        Ok(parsed) => Ok(Loaded {
            palette: parsed.palette,
            mode: parsed.mode,
            source_path: Some(output),
        }),
        #[cfg(unix)]
        Err(initial_error) if render_queued => {
            match wait_for_file(&output, first_snapshot.as_deref(), cancel)? {
                WaitOutcome::Ready(bytes) => match parse_bytes(&bytes, &output, preference) {
                    Ok(parsed) => Ok(Loaded {
                        palette: parsed.palette,
                        mode: parsed.mode,
                        source_path: Some(output),
                    }),
                    Err(retry_error) => Err(Error::ProviderRetry {
                        provider: PROVIDER_NAME,
                        initial: Box::new(initial_error),
                        retry: Box::new(retry_error),
                    }),
                },
                WaitOutcome::TimedOut => {
                    match read_export(&output)
                        .and_then(|bytes| parse_bytes(&bytes, &output, preference))
                    {
                        Ok(parsed) => Ok(Loaded {
                            palette: parsed.palette,
                            mode: parsed.mode,
                            source_path: Some(output),
                        }),
                        Err(retry_error) => Err(Error::ProviderRetry {
                            provider: PROVIDER_NAME,
                            initial: Box::new(initial_error),
                            retry: Box::new(Error::provider(
                                PROVIDER_NAME,
                                "wait_for_render",
                                format!(
                                    "timed out after {}ms waiting for {}; last error: {retry_error}",
                                    RENDER_WAIT_BUDGET.as_millis(),
                                    output.display()
                                ),
                            )),
                        }),
                    }
                }
            }
        }
        Err(initial_error) => {
            let _ = first_snapshot;
            if let Some(prerequisite) = ipc_error.or(stage_error) {
                Err(Error::ProviderRetry {
                    provider: PROVIDER_NAME,
                    initial: Box::new(prerequisite),
                    retry: Box::new(initial_error),
                })
            } else {
                Err(initial_error)
            }
        }
    }
}

#[cfg(any(unix, test))]
fn read_export(path: &Path) -> Result<Vec<u8>, Error> {
    regular_file::read_bounded(path, MAX_NOCTALIA_EXPORT_BYTES, SymlinkPolicy::Follow)
        .map(|read| read.contents)
        .map_err(|source| Error::Read {
            path: path.to_owned(),
            source,
        })
}

#[cfg(any(unix, test))]
fn parse_bytes(bytes: &[u8], path: &Path, preference: ModePreference) -> Result<Parsed, Error> {
    let contents = std::str::from_utf8(bytes).map_err(|error| Error::Read {
        path: path.to_owned(),
        source: std::io::Error::new(std::io::ErrorKind::InvalidData, error),
    })?;
    parse(contents, path, preference)
}

#[cfg(any(unix, test))]
fn sync_template(path: &Path) -> Result<SyncOutcome, Error> {
    let file = crate::persistence::File::new(path.to_path_buf());
    let existing = match file.read() {
        Ok(Some(bytes)) if bytes == TEMPLATE.as_bytes() => return Ok(SyncOutcome::Unchanged),
        Ok(existing) => existing,
        Err(error) => {
            return Err(Error::provider(
                PROVIDER_NAME,
                "sync_template",
                format!("cannot inspect {}: {error}", path.display()),
            ));
        }
    };
    file.write(existing.as_deref(), TEMPLATE.as_bytes())
        .map_err(|error| {
            Error::provider(
                PROVIDER_NAME,
                "sync_template",
                format!("cannot stage {}: {error}", path.display()),
            )
        })?;
    Ok(SyncOutcome::Updated)
}

#[cfg(any(unix, test))]
fn render_managed_config(template_path: &Path, output_path: &Path) -> Result<String, Error> {
    let Some(input_path) = template_path.to_str() else {
        return Err(Error::provider(
            PROVIDER_NAME,
            "sync_config",
            format!("non-UTF-8 template path: {}", template_path.display()),
        ));
    };
    let Some(output_path_str) = output_path.to_str() else {
        return Err(Error::provider(
            PROVIDER_NAME,
            "sync_config",
            format!("non-UTF-8 output path: {}", output_path.display()),
        ));
    };
    let body = toml::to_string(&ManagedConfig {
        theme: ManagedTheme {
            templates: ManagedTemplates {
                user: ManagedUsers {
                    gds: UserTemplate {
                        input_path,
                        output_path: output_path_str,
                    },
                },
            },
        },
    })
    .map_err(|error| {
        Error::provider(
            PROVIDER_NAME,
            "sync_config",
            format!("cannot serialize managed config: {error}"),
        )
    })?;
    Ok(format!("{MANAGED_HEADER}{body}"))
}

#[cfg(any(unix, test))]
fn sync_config(
    config_path: &Path,
    template_path: &Path,
    output_path: &Path,
) -> Result<SyncOutcome, Error> {
    let expected = render_managed_config(template_path, output_path)?;
    if std::fs::symlink_metadata(config_path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Ok(SyncOutcome::SkippedUserManaged);
    }
    let file = crate::persistence::File::new(config_path.to_path_buf());
    let existing = match file.read() {
        Ok(None) => None,
        Ok(Some(bytes)) if bytes == expected.as_bytes() => return Ok(SyncOutcome::Unchanged),
        Ok(Some(bytes))
            if std::str::from_utf8(&bytes).is_ok_and(|text| text.starts_with(MANAGED_HEADER)) =>
        {
            Some(bytes)
        }
        Ok(Some(_)) => return Ok(SyncOutcome::SkippedUserManaged),
        Err(error) => {
            return Err(Error::provider(
                PROVIDER_NAME,
                "sync_config",
                format!("cannot inspect {}: {error}", config_path.display()),
            ));
        }
    };
    file.write(existing.as_deref(), expected.as_bytes())
        .map_err(|error| {
            Error::provider(
                PROVIDER_NAME,
                "sync_config",
                format!("cannot write {}: {error}", config_path.display()),
            )
        })?;
    Ok(SyncOutcome::Updated)
}

#[cfg(unix)]
fn send_ipc(socket: &Path, command: &str) -> Result<(), Error> {
    use std::{
        io::{Read, Write},
        net::Shutdown,
        os::unix::net::UnixStream,
    };
    let mut stream = UnixStream::connect(socket).map_err(|error| {
        Error::provider(
            PROVIDER_NAME,
            "ipc_connect",
            format!("cannot connect to {}: {error}", socket.display()),
        )
    })?;
    let _ = stream.set_write_timeout(Some(IPC_TIMEOUT));
    let _ = stream.set_read_timeout(Some(IPC_TIMEOUT));
    stream.write_all(command.as_bytes()).map_err(|error| {
        Error::provider(
            PROVIDER_NAME,
            "ipc_write",
            format!(
                "failed sending `{command}` to {}: {error}",
                socket.display()
            ),
        )
    })?;
    stream.shutdown(Shutdown::Write).map_err(|error| {
        Error::provider(
            PROVIDER_NAME,
            "ipc_write",
            format!(
                "failed closing write half for `{command}` on {}: {error}",
                socket.display()
            ),
        )
    })?;
    let mut response = String::new();
    stream
        .take(MAX_IPC_RESPONSE_BYTES)
        .read_to_string(&mut response)
        .map_err(|error| {
            Error::provider(
                PROVIDER_NAME,
                "ipc_read",
                format!(
                    "failed reading `{command}` reply from {}: {error}",
                    socket.display()
                ),
            )
        })?;
    if response.starts_with("ok") {
        Ok(())
    } else {
        Err(Error::provider(
            PROVIDER_NAME,
            "ipc_command",
            format!(
                "command `{command}` rejected by {}: {:?}",
                socket.display(),
                response.trim()
            ),
        ))
    }
}

#[cfg(unix)]
fn wait_for_file(
    path: &Path,
    previous: Option<&[u8]>,
    cancel: Option<&CancellationToken>,
) -> Result<WaitOutcome, Error> {
    let deadline = Instant::now() + RENDER_WAIT_BUDGET;
    loop {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(Error::Cancelled);
        }
        if let Ok(read) =
            regular_file::read_bounded(path, MAX_NOCTALIA_EXPORT_BYTES, SymlinkPolicy::Follow)
            && !read.contents.is_empty()
            && previous != Some(read.contents.as_slice())
        {
            return Ok(WaitOutcome::Ready(read.contents));
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(WaitOutcome::TimedOut);
        }
        std::thread::sleep(RENDER_POLL_INTERVAL.min(deadline.saturating_duration_since(now)));
    }
}

/// Resolve the requested UI and terminal scheme from a rendered Noctalia v5 export.
///
/// # Errors
/// Rejects malformed JSON, unsupported `schema_version`, invalid active mode when
/// following `System`, missing requested schemes, incomplete role pairs, or partial
/// terminal exports.
pub(super) fn parse(
    contents: &str,
    path: &Path,
    preference: ModePreference,
) -> Result<Parsed, Error> {
    let export: Export = serde_json::from_str(contents).map_err(|source| Error::Json {
        path: path.to_owned(),
        source,
    })?;
    if let Some(version) = export.extensions.get("schema_version")
        && version.as_u64() != Some(SCHEMA_VERSION)
    {
        return Err(Error::invalid(
            "schema_version",
            "unsupported Noctalia theme schema version",
        ));
    }
    let active = export.mode.as_ref().and_then(serde_json::Value::as_str);
    let mode = material::resolve_mode(active, preference, "Noctalia")?;
    let mut palette = material::palette(&export.colors, mode, "Noctalia")?;
    let name = material::scheme_name(mode);
    if let Some(terminal) = export.extensions.get("terminal") {
        // A present terminal section is atomic: never mix partial roles with fallbacks.
        let scheme = terminal
            .get(name)
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| {
                Error::invalid(
                    format!("terminal.{name}"),
                    "requested Noctalia terminal scheme is missing or not an object",
                )
            })?;
        palette.terminal = TerminalColors {
            foreground: terminal_role(scheme, name, "foreground")?,
            background: terminal_role(scheme, name, "background")?,
            cursor: terminal_role(scheme, name, "cursor")?,
            cursor_text: terminal_role(scheme, name, "cursor_text")?,
            selection: terminal_role(scheme, name, "selection")?,
            selection_text: terminal_role(scheme, name, "selection_text")?,
            normal: terminal_ansi(scheme, name, "normal")?,
            bright: terminal_ansi(scheme, name, "bright")?,
        };
    }
    Ok(Parsed { palette, mode })
}

/// # Errors
/// Rejects missing, non-string, or malformed hexadecimal terminal colors.
fn terminal_role(
    scheme: &serde_json::Map<String, serde_json::Value>,
    scheme_name: &str,
    role: &str,
) -> Result<Color, Error> {
    let field = format!("terminal.{scheme_name}.{role}");
    let value = scheme
        .get(role)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            Error::invalid(
                &field,
                "required Noctalia terminal color is missing or not a string",
            )
        })?;
    hex_color(value, &field, false)
}

/// # Errors
/// Rejects missing arrays, arrays without all 8 ANSI entries, or invalid hex colors.
fn terminal_ansi(
    scheme: &serde_json::Map<String, serde_json::Value>,
    scheme_name: &str,
    group: &str,
) -> Result<[Color; 8], Error> {
    let field = format!("terminal.{scheme_name}.{group}");
    let entries = scheme
        .get(group)
        .and_then(serde_json::Value::as_array)
        .filter(|entries| entries.len() == 8)
        .ok_or_else(|| {
            Error::invalid(
                &field,
                "expected an array of 8 Noctalia ANSI terminal colors",
            )
        })?;
    let mut colors = [Color::TRANSPARENT; 8];
    for (index, (slot, entry)) in colors.iter_mut().zip(entries).enumerate() {
        let item_field = format!("{field}[{index}]");
        let value = entry.as_str().ok_or_else(|| {
            Error::invalid(
                &item_field,
                "required Noctalia terminal color is missing or not a string",
            )
        })?;
        *slot = hex_color(value, &item_field, false)?;
    }
    Ok(colors)
}

#[cfg(test)]
mod tests;
