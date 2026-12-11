use std::{fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt, path::Path, sync::Arc};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Draft metadata identifies an immutable copy. Freshly selected bytes travel to the
/// first database transaction, then recovered drafts load only their metadata.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Attachment {
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline: Option<Uuid>,
    pub name: String,
    pub size: u64,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(skip)]
    pub bytes: Option<Arc<[u8]>>,
}

impl Attachment {
    pub fn snapshot(path: &Path, progress: impl FnMut(u64, u64)) -> Result<Self> {
        Self::snapshot_limited(path, u64::MAX, progress)
    }
    pub fn snapshot_limited(
        path: &Path,
        limit: u64,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<Self> {
        let name = path
            .file_name()
            .context("Choose a file")?
            .to_string_lossy()
            .into_owned();
        ensure!(
            !name.chars().any(char::is_control),
            "Invalid attachment filename"
        );
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NONBLOCK)
            .open(path)
            .with_context(|| name.clone())?;
        let metadata = file.metadata()?;
        ensure!(metadata.is_file(), "{name}: choose a regular file");
        ensure!(metadata.len() <= limit, "File exceeds the allowed size");
        let mut bytes = Vec::new();
        let mut block = [0u8; 65536];
        loop {
            let count = file.read(&mut block).with_context(|| name.clone())?;
            if count == 0 {
                break;
            }
            ensure!(
                bytes.len() as u64 + count as u64 <= limit,
                "File exceeds the allowed size"
            );
            bytes.extend_from_slice(&block[..count]);
            progress(bytes.len() as u64, metadata.len());
        }
        Ok(Self::from_bytes(name, bytes.into()))
    }

    pub fn from_bytes(name: String, bytes: Arc<[u8]>) -> Self {
        Self {
            id: Uuid::new_v4(),
            inline: None,
            name,
            size: bytes.len() as u64,
            mime: None,
            bytes: Some(bytes),
        }
    }
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ThreadHeaders {
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct OutgoingAttachment {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cid: Option<String>,
    pub mime: Option<String>,
    pub name: String,
    pub content: String,
}
