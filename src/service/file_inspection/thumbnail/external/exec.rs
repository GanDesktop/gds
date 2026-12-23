//! Executable `$PATH` lookup and FreeDesktop `.thumbnailer` `Exec=` argv parsing/expansion.

use std::{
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
    if program.as_os_str().is_empty() {
        return None;
    }
    if program.is_absolute() || program.components().count() > 1 {
        return is_executable_file(program).then(|| program.to_path_buf());
    }
    which::which_global(program).ok()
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
    shell_words::split(input).map_err(|_| "unterminated quote in Exec entry")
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
