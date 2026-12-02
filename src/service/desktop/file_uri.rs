//! RFC 8089 local `file://` URI codecs and FreeDesktop clipboard URI-list parsers.

use std::path::{Path, PathBuf};

use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, percent_encode};

const FILE_URI_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'\\')
    .add(b'^')
    .add(b'[')
    .add(b']');

/// Intent header carried on the first line of `x-special/gnome-copied-files`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GnomeCopiedAction {
    Copy,
    Cut,
}

/// Encode an absolute local filesystem path as a `file://` URI preserving raw Unix bytes.
#[must_use]
pub fn encode_local_file_uri(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let encoded = percent_encode(path.as_os_str().as_bytes(), FILE_URI_ENCODE_SET);
        format!("file://{encoded}")
    }
    #[cfg(not(unix))]
    {
        url::Url::from_file_path(path)
            .map(|url| url.to_string())
            .unwrap_or_else(|()| format!("file://{}", path.to_string_lossy()))
    }
}

/// Current local hostname for RFC 8089 file URIs. Keep one value per batch so
/// a subsequent operation can observe a hostname change.
#[must_use]
pub fn local_hostname() -> Option<String> {
    #[cfg(unix)]
    if let Some(host) = nix::unistd::gethostname()
        .ok()
        .and_then(|s| s.into_string().ok())
        && !host.trim().is_empty()
    {
        return Some(host.trim().to_owned());
    }
    std::env::var("HOSTNAME")
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// Return whether `host` refers to the local machine per RFC 8089 §2
/// (empty authority, `localhost`, or the current host's name, ASCII case-insensitively).
#[must_use]
pub fn is_local_file_host(host: &str) -> bool {
    is_local_file_host_with(host, local_hostname().as_deref())
}

/// Return whether `host` refers to the local machine given an explicit `local_hostname`.
#[must_use]
pub fn is_local_file_host_with(host: &str, local_hostname: Option<&str>) -> bool {
    host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || local_hostname
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .is_some_and(|name| host.eq_ignore_ascii_case(name))
}

/// Parse a strict RFC 8089 local `file:` URL (rejecting foreign hosts, userinfo, ports,
/// queries, fragments, relative `file:path` forms, and embedded NUL bytes) while preserving
/// raw Unix path bytes.
#[must_use]
pub fn parse_strict_local_file_url(uri: &str) -> Option<PathBuf> {
    parse_strict_local_file_url_with_host(uri, local_hostname().as_deref())
}

/// Parse a strict RFC 8089 local `file:` URL against an explicit `local_hostname`, preserving
/// raw Unix path bytes.
#[must_use]
pub fn parse_strict_local_file_url_with_host(
    uri: &str,
    local_hostname: Option<&str>,
) -> Option<PathBuf> {
    let parsed = url::Url::parse(uri).ok()?;
    let absolute = uri
        .split_once(':')
        .is_some_and(|(_, rest)| rest.starts_with('/'));
    if uri.as_bytes().contains(&0)
        || !absolute
        || parsed.scheme() != "file"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed
            .host_str()
            .is_some_and(|host| !is_local_file_host_with(host, local_hostname))
    {
        return None;
    }
    // `url::Url::to_file_path()` rejects non-`localhost` hostnames on Unix; decode the validated
    // URL path directly on Unix (preserving raw bytes) and normalize the host on other platforms.
    #[cfg(unix)]
    {
        decode_local_file_path(parsed.path())
    }
    #[cfg(not(unix))]
    {
        let normalized = if parsed.host_str().is_some() {
            url::Url::parse(&format!("file://{}", parsed.path())).ok()?
        } else {
            parsed
        };
        let path = normalized.to_file_path().ok()?;
        if !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0) {
            return None;
        }
        Some(path)
    }
}

/// Parse a local `file://` URI (empty host, `localhost`, or the system's local hostname)
/// preserving raw Unix bytes.
#[must_use]
pub fn parse_local_file_uri(uri: &str) -> Option<PathBuf> {
    parse_local_file_uri_with_host(uri, local_hostname().as_deref())
}

/// Parse a local `file://` URI against an explicit `local_hostname`, preserving raw Unix bytes.
#[must_use]
pub fn parse_local_file_uri_with_host(uri: &str, local_hostname: Option<&str>) -> Option<PathBuf> {
    let (scheme, rest) = uri.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let (authority, encoded_path) = if rest.starts_with('/') {
        ("", rest)
    } else {
        let slash = rest.find('/')?;
        (&rest[..slash], &rest[slash..])
    };
    if !is_local_file_host_with(authority, local_hostname) {
        return None;
    }
    let path_without_query = encoded_path
        .split(['?', '#'])
        .next()
        .unwrap_or(encoded_path);
    decode_local_file_path(path_without_query)
}

/// Split a `text/uri-list` payload into non-empty, non-comment URI lines per RFC 2483.
#[must_use]
pub fn parse_uri_list(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect()
}

/// Parse a `text/uri-list` payload into strict local filesystem paths, ignoring non-local
/// or malformed entries.
#[must_use]
pub fn parse_local_uri_list(text: &str) -> Vec<PathBuf> {
    parse_local_uri_list_with_host(text, local_hostname().as_deref())
}

/// Parse a `text/uri-list` payload into strict local filesystem paths against an explicit
/// `local_hostname`, ignoring non-local or malformed entries.
#[must_use]
pub fn parse_local_uri_list_with_host(text: &str, local_hostname: Option<&str>) -> Vec<PathBuf> {
    parse_uri_list(text)
        .into_iter()
        .filter_map(|uri| parse_strict_local_file_url_with_host(uri, local_hostname))
        .collect()
}

/// Parse an `x-special/gnome-copied-files` payload into its `copy`/`cut` intent and
/// the non-empty, non-comment URI lines that follow.
///
/// Returns `None` if the intent header line is missing or is neither `"copy"` nor `"cut"`.
#[must_use]
pub fn parse_gnome_copied_files(text: &str) -> Option<(GnomeCopiedAction, Vec<&str>)> {
    let (intent, rest) = text.split_once('\n')?;
    let action = match intent.strip_suffix('\r').unwrap_or(intent) {
        "copy" => GnomeCopiedAction::Copy,
        "cut" => GnomeCopiedAction::Cut,
        _ => return None,
    };
    Some((action, parse_uri_list(rest)))
}

fn decode_local_file_path(encoded_path: &str) -> Option<PathBuf> {
    let decoded: Vec<u8> = percent_decode_str(encoded_path).collect();
    if decoded.is_empty() || decoded.contains(&0) {
        return None;
    }
    #[cfg(unix)]
    {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};
        let path = PathBuf::from(OsString::from_vec(decoded));
        path.is_absolute().then_some(path)
    }
    #[cfg(not(unix))]
    {
        let text = String::from_utf8(decoded).ok()?;
        let path = PathBuf::from(text);
        path.is_absolute().then_some(path)
    }
}

#[cfg(test)]
mod tests;
