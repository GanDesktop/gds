//! Leaf-name conflict detection, free-name suggestions, and named transfer targets.
//!
//! Pure leaf-name validation, splitting, and numbering live in [`crate::entities::file::names`]
//! and are re-exported here for file-operation callers.

use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
};

pub use crate::entities::file::names::{
    NameError, numbered, split_name, stem_selection_end, validate,
};

/// How many numbered candidates are tried before giving up on a name.
const MAX_NAME_ATTEMPTS: u32 = 10_000;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("operation cancelled")]
    Cancelled,
    #[error(transparent)]
    Task(#[from] gds::service::task_manager::Error),
    #[error(transparent)]
    Name(#[from] NameError),
    #[error("cannot inspect {path}: {source}")]
    Filesystem {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("no unused name was found for {name} in {directory}")]
    Exhausted { directory: PathBuf, name: String },
}

/// A source transferred as `name` instead of its original leaf.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedTarget {
    pub source: PathBuf,
    pub name: OsString,
}

impl NamedTarget {
    pub fn new(source: PathBuf, name: OsString) -> Self {
        Self { source, name }
    }
}

/// Pick a name free from `reserved` purely in memory (zero filesystem I/O).
///
/// The original name is preferred; otherwise ` (2)`, ` (3)`, … are appended.
/// Suitable for UI-thread name suggestions where creation itself remains authoritative.
///
/// # Errors
/// Rejects an invalid original name or reports exhaustion after [`MAX_NAME_ATTEMPTS`].
pub fn free_name_in_memory(
    original: &OsStr,
    reserved: &HashSet<OsString>,
) -> Result<OsString, Error> {
    validate(original)?;
    if !reserved.contains(original) {
        return Ok(original.to_owned());
    }
    for index in 2..=MAX_NAME_ATTEMPTS {
        let candidate = numbered(original, index);
        if !reserved.contains(&candidate) {
            return Ok(candidate);
        }
    }
    Err(Error::Exhausted {
        directory: PathBuf::new(),
        name: original.to_string_lossy().escape_debug().to_string(),
    })
}

/// Pick a name in `directory` free both on disk and from `reserved`.
///
/// The original name is preferred; otherwise ` (2)`, ` (3)`, … are appended.
///
/// # Errors
/// Rejects an invalid original name and reports directories whose entries
/// cannot be inspected.
pub fn free_name(
    directory: &Path,
    original: &OsStr,
    reserved: &HashSet<OsString>,
) -> Result<OsString, Error> {
    validate(original)?;
    if is_free(directory, original, reserved)? {
        return Ok(original.to_owned());
    }
    for index in 2..=MAX_NAME_ATTEMPTS {
        let candidate = numbered(original, index);
        if is_free(directory, &candidate, reserved)? {
            return Ok(candidate);
        }
    }
    Err(Error::Exhausted {
        directory: directory.to_owned(),
        name: original.to_string_lossy().escape_debug().to_string(),
    })
}

/// The leaf a source will be transferred as, honoring an explicit choice.
pub fn target_name<'a>(source: &'a Path, chosen: &'a [NamedTarget]) -> &'a OsStr {
    chosen
        .iter()
        .find(|target| target.source == source)
        .map_or_else(
            || source.file_name().unwrap_or(source.as_os_str()),
            |target| target.name.as_os_str(),
        )
}

/// # Errors
/// Propagates filesystem errors other than `NotFound` when probing `directory`.
fn is_free(directory: &Path, name: &OsStr, reserved: &HashSet<OsString>) -> Result<bool, Error> {
    Ok(!reserved.contains(name) && !exists(directory.join(name))?)
}

/// # Errors
/// Propagates filesystem inspection errors other than `NotFound`.
fn exists(path: PathBuf) -> Result<bool, Error> {
    match fs::symlink_metadata(&path) {
        Ok(_) => Ok(true),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(Error::Filesystem { path, source }),
    }
}

#[cfg(test)]
mod tests;
