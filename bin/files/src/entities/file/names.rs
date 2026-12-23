//! Filesystem-independent leaf-name validation, splitting, and numbering.
//!
//! Names stay [`OsString`]s: source paths are never rebuilt from a lossy
//! display string, and a numbered name derived from a non-UTF-8 leaf keeps
//! its original bytes.

use std::{
    ffi::{OsStr, OsString},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    #[error("the name is empty")]
    Empty,
    #[error("the name contains a path separator")]
    Separator,
    #[error("the name is a reserved directory name")]
    Reserved,
    #[error("the name contains an invalid character")]
    Invalid,
}

impl NameError {
    /// Message id describing this rejection in the file manager's dialogs.
    pub fn label_id(self) -> &'static str {
        match self {
            Self::Empty => "transfer-name-empty",
            Self::Separator => "transfer-name-separator",
            Self::Reserved => "transfer-name-reserved",
            Self::Invalid => "transfer-name-invalid",
        }
    }
}

/// Check one leaf name; no filesystem access is performed.
///
/// The comparison is byte-exact: leading and trailing spaces are legal names
/// and are never trimmed implicitly.
///
/// # Errors
/// Rejects empty names, path separators, NUL bytes and the reserved names `.`
/// and `..`.
pub fn validate(name: &OsStr) -> Result<(), NameError> {
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    let bytes = name.as_encoded_bytes();
    if bytes.contains(&b'/') || (cfg!(windows) && bytes.contains(&b'\\')) {
        return Err(NameError::Separator);
    }
    if bytes.contains(&0) {
        return Err(NameError::Invalid);
    }
    if name == OsStr::new(".") || name == OsStr::new("..") {
        return Err(NameError::Reserved);
    }
    Ok(())
}

/// Components of a leaf name split into its editable stem and extension(s).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SplitName<'a> {
    pub stem: &'a OsStr,
    pub compound_mid: Option<&'a OsStr>,
    pub extension: &'a OsStr,
}

/// Split `original` into stem and extension, recognizing common compound `.tar.<ext>` archives
/// (`archive.tar.gz` → stem `archive`, extensions `.tar.gz`) while keeping leading-dot names
/// (`.env`, `.tar.gz`, `..name`) intact as whole stems.
pub fn split_name(original: &OsStr) -> Option<SplitName<'_>> {
    let path = Path::new(original);
    let (stem, extension) = (path.file_stem()?, path.extension()?);
    if stem.is_empty() || stem == OsStr::new(".") || stem == OsStr::new("..") {
        return None;
    }
    if is_tar_compression_ext(extension) {
        if stem.eq_ignore_ascii_case(OsStr::new(".tar")) {
            return None;
        }
        let inner_path = Path::new(stem);
        if let (Some(inner_stem), Some(inner_ext)) =
            (inner_path.file_stem(), inner_path.extension())
            && inner_ext.eq_ignore_ascii_case(OsStr::new("tar"))
            && !inner_stem.is_empty()
            && inner_stem != OsStr::new(".")
            && inner_stem != OsStr::new("..")
        {
            return Some(SplitName {
                stem: inner_stem,
                compound_mid: Some(inner_ext),
                extension,
            });
        }
    }
    Some(SplitName {
        stem,
        compound_mid: None,
        extension,
    })
}

fn is_tar_compression_ext(ext: &OsStr) -> bool {
    let Some(ext) = ext.to_str() else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "gz" | "xz" | "bz2" | "zst" | "lz" | "lzma" | "lz4" | "br" | "lzo" | "z"
    )
}

/// Byte offset marking the end of `display`'s stem for rename/save selection,
/// preserving compound `.tar.<ext>` extensions and keeping leading-dot names intact.
#[must_use]
pub fn stem_selection_end(display: &str) -> usize {
    if let Some(parts) = split_name(OsStr::new(display))
        && let Some(stem) = parts.stem.to_str()
        && display.starts_with(stem)
        && display.as_bytes().get(stem.len()) == Some(&b'.')
    {
        return stem.len();
    }
    display.len()
}

/// Insert a numbered marker before the extension: `report.pdf` becomes
/// `report (2).pdf`, `archive.tar.gz` becomes `archive (2).tar.gz`, while `.env`
/// and extensionless names keep their whole original text as the stem.
pub fn numbered(original: &OsStr, index: u32) -> OsString {
    let marker = format!(" ({index})");
    match split_name(original) {
        Some(parts) => {
            let mut name = parts.stem.to_os_string();
            name.push(marker);
            if let Some(mid) = parts.compound_mid {
                name.push(".");
                name.push(mid);
            }
            name.push(".");
            name.push(parts.extension);
            name
        }
        None => {
            let mut name = original.to_os_string();
            name.push(marker);
            name
        }
    }
}

#[cfg(test)]
mod tests;
