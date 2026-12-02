//! Executable `$PATH` lookup and FreeDesktop `.thumbnailer` `Exec=` argv parsing/expansion.

use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
};

pub(super) fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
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

pub(super) fn find_in_path(program: impl AsRef<OsStr>) -> Option<PathBuf> {
    let program = Path::new(program.as_ref());
    if program.is_absolute() || program.components().count() > 1 {
        return is_executable_file(program).then(|| program.to_path_buf());
    }
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(program);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub(super) fn has_placeholder(arg: &str, code: char) -> bool {
    let mut chars = arg.chars();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            match chars.next() {
                Some('%') => {}
                Some(next) if next == code => return true,
                _ => {}
            }
        }
    }
    false
}

/// Parse an XDG `Exec` string into argv tokens following GLib `g_shell_parse_argv` quoting rules.
pub(super) fn parse_exec_argv(input: &str) -> Result<Vec<String>, &'static str> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
        } else if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => match chars.peek().copied() {
                    Some(next @ ('"' | '\\' | '$' | '`' | '\n')) => {
                        chars.next();
                        if next != '\n' {
                            current.push(next);
                        }
                    }
                    _ => current.push('\\'),
                },
                _ => current.push(ch),
            }
        } else {
            match ch {
                '\'' => {
                    in_single = true;
                    in_token = true;
                }
                '"' => {
                    in_double = true;
                    in_token = true;
                }
                '\\' => {
                    in_token = true;
                    if let Some(next) = chars.next()
                        && next != '\n'
                    {
                        current.push(next);
                    }
                }
                c if c.is_ascii_whitespace() => {
                    if in_token {
                        args.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                _ => {
                    in_token = true;
                    current.push(ch);
                }
            }
        }
    }

    if in_single || in_double {
        return Err("unterminated quote in Exec entry");
    }
    if in_token {
        args.push(current);
    }
    Ok(args)
}

pub(super) fn expand_exec_argv(
    template: &[String],
    resolved_executable: &Path,
    input_path: &Path,
    input_uri: &str,
    output_path: &Path,
    size: u32,
) -> Vec<OsString> {
    let size_str = size.to_string();
    let mut expanded = Vec::with_capacity(template.len());
    for (idx, token) in template.iter().enumerate() {
        if idx == 0 && !token.contains('%') {
            expanded.push(resolved_executable.as_os_str().to_os_string());
            continue;
        }
        let mut arg = OsString::new();
        let mut chars = token.chars();
        while let Some(ch) = chars.next() {
            if ch == '%' {
                match chars.next() {
                    Some('i') => arg.push(input_path.as_os_str()),
                    Some('u') => arg.push(input_uri),
                    Some('o') => arg.push(output_path.as_os_str()),
                    Some('s') => arg.push(&size_str),
                    Some('%') => arg.push("%"),
                    Some(other) => {
                        arg.push("%");
                        let mut buf = [0u8; 4];
                        arg.push(other.encode_utf8(&mut buf));
                    }
                    None => arg.push("%"),
                }
            } else {
                let mut buf = [0u8; 4];
                arg.push(ch.encode_utf8(&mut buf));
            }
        }
        expanded.push(arg);
    }
    expanded
}
