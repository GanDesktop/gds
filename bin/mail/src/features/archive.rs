//! Mail kept independently of every server account and its downloadable cache.
use crate::{
    entities::{
        archive::{Archive, Stored},
        inbox::normalized_folder,
        message::Message,
    },
    features::transport,
    shared::data::data_dir,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{io::Read, path::Path};
mod exchange;
use crate::entities::archive::mbox;
mod staged;
pub(crate) use exchange::{Report, export, import};
pub(crate) fn open() -> Result<Archive> {
    Archive::open(&data_dir()?.join("local-mail.sqlite3"))
}
pub(crate) fn read(id: &str) -> Result<Message> {
    let db = open()?;
    let mut blob = db.raw(id)?;
    ensure!(
        blob.len() <= crate::entities::message::mime::MAX_DOCUMENT,
        "This message exceeds the reader limit. Export its original EML to read it externally."
    );
    let mut raw = Vec::with_capacity(blob.len());
    blob.read_to_end(&mut raw)?;
    Message::parse(&raw)
}
#[derive(Debug, Serialize)]
pub(crate) struct Archived {
    pub stored: Stored,
    pub remote_action: Option<transport::actions::Entry>,
    pub remote_error: Option<String>,
}
pub(crate) fn from_server(
    account: &transport::Account,
    folder: &str,
    epoch: u32,
    uid: u32,
    destination: &str,
    trash: Option<&str>,
    online: bool,
) -> Result<Archived> {
    let key = account.incoming_key()?;
    let folder = normalized_folder(&key, folder)?;
    let remote = serde_json::to_string(&(&key, folder, epoch, uid))?;
    let mut db = open()?;
    db.require_folder(destination)?;
    let stored = match db.remote_copy(destination, &remote)? {
        Some(id) => Stored {
            id,
            duplicate: true,
        },
        None => {
            let mut file = transport::archive_body::spool(account, folder, epoch, uid, online)?;
            db.put(
                destination,
                file.as_file_mut(),
                &format!("{folder} · UID {uid}"),
                Some(&remote),
                &|| true,
            )?
        }
    };
    let removal = trash
        .map(|target| {
            transport::actions::archive_removal(account, folder, epoch, uid, target, online)
        })
        .transpose();
    Ok(match removal {
        Ok(remote_action) => Archived {
            stored,
            remote_action,
            remote_error: None,
        },
        Err(e) => Archived {
            stored,
            remote_action: None,
            remote_error: Some(format!("{e:#}")),
        },
    })
}
pub(crate) fn restore(path: &Path) -> Result<usize> {
    open()?
        .restore(path)
        .context("Could not restore local mail")
}

#[cfg(test)]
mod tests;
