//! Shared MIME-Info based executable detection for the `+x` open gate.
//!
//! Filesystems such as FAT32, exFAT, NTFS, and CIFS/SMB frequently mount every
//! regular file with `0755` permissions. Checking POSIX execute bits alone
//! blocks ordinary documents (`.pdf`, `.txt`, `.md`, `.svg`, `.docx`, `.html`).
//! Instead, this classifier inspects the file header for disguised scripts or
//! binaries and consults installed FreeDesktop `shared-mime-info` rules
//! (`globs2` / `globs`, `aliases`, `subclasses`) to gate only genuinely
//! executable types and desktop launchers.

use super::mime::MimeDatabase;
use std::{
    collections::{HashSet, VecDeque},
    path::Path,
};

const EXECUTABLE_MIMES: &[&str] = &[
    "application/x-executable",
    "application/x-sharedlib",
    "application/x-pie-executable",
    "application/x-desktop",
    "application/x-shellscript",
    "application/x-csh",
    "application/x-ms-dos-executable",
    "application/vnd.microsoft.portable-executable",
    "application/x-mach-binary",
    "application/x-bat",
    "application/x-msi",
    "application/java-archive",
    "application/x-java-archive",
    "application/java",
    "application/wasm",
    "application/vnd.android.dex",
    "application/vnd.android.dey",
];

const FALLBACK_EXECUTABLE_EXTENSIONS: &[&str] = &[
    "appimage", "awk", "bat", "bash", "bin", "cjs", "cmd", "com", "csh", "desktop", "dll", "elf",
    "exe", "fish", "jar", "js", "ksh", "lua", "mjs", "msi", "pl", "py", "rb", "run", "sh", "so",
    "zsh",
];

impl MimeDatabase {
    fn is_executable_mime(&self, mime: &str) -> bool {
        let name = mime.trim().to_ascii_lowercase();
        let mut queue = VecDeque::from([self.unalias(&name).into_owned()]);
        let mut seen = HashSet::new();
        while let Some(mime) = queue.pop_front() {
            if EXECUTABLE_MIMES.contains(&mime.as_str()) {
                return true;
            }
            if seen.insert(mime.clone()) {
                queue.extend(self.direct_parents(&mime));
            }
        }
        false
    }

    pub(super) fn requires_application(
        &self,
        original_path: &Path,
        resolved_path: &Path,
        header: &[u8],
    ) -> bool {
        // 1. Content checks run first so an executable script or binary disguised under a
        // harmless document/media extension is always gated.
        if header.starts_with(b"#!") || header.starts_with(b"\x7fELF") {
            return true;
        }
        if looks_like_desktop_entry(header) {
            return true;
        }
        if let Some(kind) = infer::get(header)
            && self.is_executable_mime(kind.mime_type())
        {
            return true;
        }

        // 2. Respect explicit `user.mime_type` xattr when set on Linux.
        if let Some(xattr_mime) = read_xattr_mime_type(resolved_path)
            && self.is_executable_mime(&xattr_mime)
        {
            return true;
        }

        // 3. Consult Shared MIME-Info globs and subclass hierarchy for both symlink and target
        // names, with a minimal extension fallback if no XDG MIME database is installed.
        [original_path, resolved_path].into_iter().any(|path| {
            if !self.has_filename_rules() {
                return has_fallback_executable_extension(path);
            }
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| {
                    self.filename_candidates(name)
                        .iter()
                        .any(|mime| self.is_executable_mime(mime))
                })
        })
    }
}

fn looks_like_desktop_entry(header: &[u8]) -> bool {
    let text = header.strip_prefix(b"\xef\xbb\xbf").unwrap_or(header);
    let Ok(text) = std::str::from_utf8(text) else {
        return false;
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        return trimmed == "[Desktop Entry]";
    }
    false
}

fn has_fallback_executable_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            FALLBACK_EXECUTABLE_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

#[cfg(target_os = "linux")]
fn read_xattr_mime_type(path: &Path) -> Option<String> {
    let mut buf = [0u8; 256];
    let count = rustix::fs::getxattr(path, "user.mime_type", &mut buf).ok()?;
    let text = std::str::from_utf8(&buf[..count]).ok()?.trim();
    let (top, sub) = text.split_once('/')?;
    if top.is_empty() || sub.is_empty() || sub.contains('/') {
        return None;
    }
    Some(text.to_ascii_lowercase())
}

#[cfg(not(target_os = "linux"))]
fn read_xattr_mime_type(_path: &Path) -> Option<String> {
    None
}

#[cfg(test)]
mod tests;
