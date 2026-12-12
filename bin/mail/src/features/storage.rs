//! File usage for all local profiles. Search repair only opens the received mail database.
use crate::{
    entities::inbox::{Store, maintenance::Check},
    shared::data::{cache_dir, data_dir, database_path},
};
use anyhow::Result;
use nix::sys::statvfs::statvfs;
use serde::Serialize;
use std::{fs, io::ErrorKind, path::Path};

#[derive(Default, Serialize)]
pub(crate) struct Usage {
    pub cache_bytes: u64,
    pub draft_bytes: u64,
    pub outbox_bytes: u64,
    pub archive_bytes: u64,
    pub other_bytes: u64,
    pub available_bytes: u64,
}

fn file_bytes(path: &Path) -> Result<u64> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    if metadata.is_file() {
        return Ok(metadata.len());
    }
    if !metadata.is_dir() {
        return Ok(0);
    }
    let mut total = 0u64;
    for child in fs::read_dir(path)? {
        total = total.saturating_add(file_bytes(&child?.path())?);
    }
    Ok(total)
}

pub(crate) fn usage() -> Result<Usage> {
    let path = data_dir()?;
    let fs = statvfs(&path)?;
    let mut usage = Usage {
        available_bytes: fs.blocks_available().saturating_mul(fs.fragment_size()),
        ..Usage::default()
    };
    for item in fs::read_dir(path)? {
        let item = item?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        let destination = match name.as_ref() {
            "drafts" => &mut usage.draft_bytes,
            "outbox" => &mut usage.outbox_bytes,
            _ if name == "inbox.sqlite3" || name.starts_with("inbox.sqlite3-") => {
                &mut usage.cache_bytes
            }
            _ if name == "local-mail.sqlite3" || name.starts_with("local-mail.sqlite3-") => {
                &mut usage.archive_bytes
            }
            _ => &mut usage.other_bytes,
        };
        *destination = destination.saturating_add(file_bytes(&item.path())?);
    }
    if let Ok(cache_root) = cache_dir() {
        for suffix in [
            "remote-images.sqlite3",
            "remote-images.sqlite3-wal",
            "remote-images.sqlite3-shm",
        ] {
            usage.cache_bytes = usage
                .cache_bytes
                .saturating_add(file_bytes(&cache_root.join(suffix)).unwrap_or(0));
        }
    }
    Ok(usage)
}
pub(crate) fn check() -> Result<Check> {
    Store::open(&database_path()?)?.check_search_storage()
}
pub(crate) fn repair() -> Result<Check> {
    Store::open(&database_path()?)?.repair_search_storage()
}
