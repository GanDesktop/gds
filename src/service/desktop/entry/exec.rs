//! Desktop Entry 1.5 `TryExec=` probing and `Exec=` field-code expansion.

use std::{env, ffi::OsString, fs, path::Path};

/// Check whether a `TryExec=` executable exists and is executable on this system.
#[must_use]
pub(in crate::service::desktop) fn try_exec_available(program: &str) -> bool {
    let candidate = Path::new(program);
    if candidate.is_absolute() || program.contains(std::path::MAIN_SEPARATOR) {
        return is_executable_file(candidate);
    }
    let Some(path_env) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path_env)
        .map(|dir| dir.join(program))
        .any(|path| is_executable_file(&path))
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        nix::unistd::access(path, nix::unistd::AccessFlags::X_OK).is_ok()
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Split and expand a Desktop Entry `Exec=` value (already unescaped for
/// general Desktop Entry string escapes by `freedesktop-desktop-entry`) per
/// Desktop Entry Spec 1.5.
pub(super) fn expand_exec(
    exec: &str,
    icon: Option<&str>,
    localized_name: &str,
    desktop_path: &Path,
    targets: &[&str],
) -> Result<Vec<OsString>, String> {
    let tokens = split_exec_tokens(exec)?;
    let mut argv: Vec<OsString> = Vec::new();

    for token in tokens {
        // Per Desktop Entry Spec 1.5, field codes must not be used inside quoted arguments.
        if token.quoted {
            argv.push(OsString::from(token.value));
            continue;
        }
        match token.value.as_str() {
            "%f" | "%u" => {
                if let Some(first) = targets.first() {
                    argv.push(OsString::from(first));
                }
            }
            "%F" | "%U" => {
                for target in targets {
                    argv.push(OsString::from(target));
                }
            }
            "%i" => {
                if let Some(icon_value) = icon.filter(|v| !v.is_empty()) {
                    argv.push(OsString::from("--icon"));
                    argv.push(OsString::from(icon_value));
                }
            }
            "%c" => {
                argv.push(OsString::from(localized_name));
            }
            "%k" => {
                argv.push(desktop_path.as_os_str().to_owned());
            }
            "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {
                // Deprecated field codes are silently ignored per specification.
            }
            other if other.contains('%') => {
                if let Some(expanded) = expand_inline_field_codes(
                    other,
                    localized_name,
                    desktop_path,
                    targets.first().copied(),
                ) {
                    argv.push(expanded);
                }
            }
            other => {
                argv.push(OsString::from(other));
            }
        }
    }

    if argv.is_empty() {
        return Err("Exec command expanded to no executable".to_owned());
    }
    if argv[0].is_empty() {
        return Err("Exec executable name is empty".to_owned());
    }
    Ok(argv)
}

fn expand_inline_field_codes(
    token: &str,
    localized_name: &str,
    desktop_path: &Path,
    first_target: Option<&str>,
) -> Option<OsString> {
    let mut out = OsString::with_capacity(token.len());
    let mut chars = token.chars();
    let mut dropped_for_missing_target = false;

    while let Some(ch) = chars.next() {
        if ch != '%' {
            let mut buf = [0u8; 4];
            out.push(ch.encode_utf8(&mut buf));
            continue;
        }
        match chars.next() {
            Some('%') => out.push("%"),
            Some('c') => out.push(localized_name),
            Some('k') => out.push(desktop_path.as_os_str()),
            Some('f' | 'u') => {
                if let Some(target) = first_target {
                    out.push(target);
                } else {
                    dropped_for_missing_target = true;
                }
            }
            Some('d' | 'D' | 'n' | 'N' | 'v' | 'm' | 'F' | 'U' | 'i') => {
                // Deprecated or standalone-only codes ignored inline.
            }
            Some(_) | None => {
                // Unknown field codes are ignored per Desktop Entry Spec 1.5.
            }
        }
    }

    if dropped_for_missing_target && out.is_empty() {
        None
    } else {
        Some(out)
    }
}

struct ExecToken {
    value: String,
    quoted: bool,
}

fn split_exec_tokens(exec: &str) -> Result<Vec<ExecToken>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quoted = false;
    let mut chars = exec.chars();

    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                in_token = true;
                quoted = true;
                loop {
                    match chars
                        .next()
                        .ok_or_else(|| "unterminated double quote".to_owned())?
                    {
                        '"' => break,
                        '\\' => match chars
                            .next()
                            .ok_or_else(|| "unterminated escape in double quotes".to_owned())?
                        {
                            escaped @ ('"' | '`' | '$' | '\\') => current.push(escaped),
                            other => {
                                current.push('\\');
                                current.push(other);
                            }
                        },
                        other => current.push(other),
                    }
                }
            }
            '\\' => {
                in_token = true;
                current.push(chars.next().unwrap_or('\\'));
            }
            c if c.is_ascii_whitespace() => {
                if in_token {
                    tokens.push(ExecToken {
                        value: std::mem::take(&mut current),
                        quoted,
                    });
                    in_token = false;
                    quoted = false;
                }
            }
            other => {
                in_token = true;
                current.push(other);
            }
        }
    }

    if in_token {
        tokens.push(ExecToken {
            value: current,
            quoted,
        });
    }

    Ok(tokens)
}
