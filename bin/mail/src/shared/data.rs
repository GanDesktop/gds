use rusqlite::Connection;
use std::{
    fs::{self, DirBuilder},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};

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

pub(crate) fn open_private_database(path: &Path) -> Result<Connection> {
    // Closing a plain descriptor for this inode would also release the process's
    // POSIX locks held by other SQLite connections (editor, outbox or IMAP).
    let db = Connection::open(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(db)
}
