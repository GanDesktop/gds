use std::{fs::DirBuilder, os::unix::fs::DirBuilderExt, path::PathBuf};

use anyhow::{Context, Result};
use directories::BaseDirs;

pub(crate) fn location() -> Result<PathBuf> {
    Ok(BaseDirs::new()
        .context("Could not locate the user's data directory")?
        .data_dir()
        .join("gds-mail"))
}

pub(crate) fn data_dir() -> Result<PathBuf> {
    let dir = location()?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .with_context(|| format!("Cannot create mail data directory {}", dir.display()))?;
    Ok(dir)
}

pub(crate) fn database_path() -> Result<PathBuf> {
    Ok(data_dir()?.join("inbox.sqlite3"))
}

pub(crate) fn archive_path() -> Result<PathBuf> {
    Ok(data_dir()?.join("local-mail.sqlite3"))
}
