//! User palettes share the built-in TOML schema and live under GDS's theme directory.
use super::{Error, Loaded, Mode, read, schema::Definition};
use directories::BaseDirs;
use std::path::{Component, Path, PathBuf};

pub use super::schema::{Metadata, SCHEMA_VERSION};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub metadata: Metadata,
}

/// # Errors
/// Reports an unavailable user configuration directory.
pub fn directory() -> Result<PathBuf, Error> {
    Ok(BaseDirs::new()
        .ok_or(Error::NoUserDirectories)?
        .config_dir()
        .join("gds/themes"))
}

/// Validate that a custom theme identifier is a non-empty UTF-8 relative path
/// inside the shared theme directory (safe for TOML persistence without lossy conversion).
///
/// # Errors
/// Rejects empty, non-UTF-8, absolute, or parent-traversing paths.
pub fn validate_relative_path(relative: &Path) -> Result<&str, Error> {
    let Some(text) = relative.to_str() else {
        return Err(Error::invalid(
            "theme path",
            "expected a UTF-8 relative path inside gds/themes",
        ));
    };
    if text.is_empty()
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(Error::invalid(
            "theme path",
            "expected a relative path inside gds/themes",
        ));
    }
    Ok(text)
}

/// # Errors
/// Rejects invalid, non-UTF-8, or outside-directory theme paths.
pub fn resolve(relative: &Path) -> Result<PathBuf, Error> {
    let _ = validate_relative_path(relative)?;
    Ok(directory()?.join(relative))
}

/// Discover TOML palettes, including theme subdirectories.
/// # Errors
/// Reports inaccessible theme directories; a missing directory is an empty catalog.
pub fn catalog() -> Result<Vec<Entry>, Error> {
    catalog_at(&directory()?)
}

fn catalog_at(root: &Path) -> Result<Vec<Entry>, Error> {
    let root = root.to_owned();
    let mut pending = vec![root.clone()];
    let mut files = Vec::new();
    while let Some(path) = pending.pop() {
        let entries = match std::fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(source) => return Err(Error::Read { path, source }),
        };
        for entry in entries {
            let entry = entry.map_err(|source| Error::Read {
                path: path.clone(),
                source,
            })?;
            let kind = entry.file_type().map_err(|source| Error::Read {
                path: entry.path(),
                source,
            })?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "toml")
            {
                let path = entry.path();
                let relative = path
                    .strip_prefix(&root)
                    .expect("entry inside theme root")
                    .to_owned();
                if let Err(error) = validate_relative_path(&relative) {
                    tracing::warn!(path = %path.display(), %error, "ignoring custom theme with unsupported path");
                    continue;
                }
                match read(&path).and_then(|text| Definition::parse_custom(&text, &path)) {
                    Ok((metadata, _)) => files.push(Entry {
                        path: relative,
                        metadata,
                    }),
                    Err(error) => tracing::warn!(%error, "ignoring invalid custom theme"),
                }
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

pub(super) fn load(relative: &Path, mode: Mode) -> Result<Loaded, Error> {
    let path = resolve(relative)?;
    parse(&read(&path)?, path, mode)
}

fn parse(text: &str, path: PathBuf, mode: Mode) -> Result<Loaded, Error> {
    let (_, definition) = Definition::parse_custom(text, &path)?;
    Ok(Loaded {
        palette: definition.palette(mode),
        mode,
        source_path: Some(path),
    })
}

#[cfg(test)]
mod tests;
