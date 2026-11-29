//! An account's current compose draft. Disk writes are serialized and use
//! the same atomic compare-and-replace as other GDS application data.

use std::{path::Path, sync::Mutex};

use anyhow::{Context, Result};
use gds::persistence::File;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Fields {
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
}

impl Fields {
    pub fn is_empty(&self) -> bool {
        self.to.is_empty()
            && self.cc.is_empty()
            && self.bcc.is_empty()
            && self.subject.is_empty()
            && self.body.is_empty()
    }
}

struct Disk {
    file: File,
    expected: Option<Vec<u8>>,
    revision: u64,
}

impl Disk {
    fn replace(&mut self, contents: Option<&Fields>) -> Result<()> {
        let bytes = serde_json::to_vec(&contents)?;
        if self.expected.as_deref() != Some(bytes.as_slice()) {
            self.file.write(self.expected.as_deref(), &bytes)?;
            self.expected = Some(bytes);
        }
        Ok(())
    }
}

#[derive(Default)]
struct Pending {
    latest: Option<(u64, Fields)>,
    writing: bool,
}

pub(crate) struct Store {
    disk: Mutex<Disk>,
    // Typing never takes the filesystem lock, even while fsync is in progress.
    pending: Mutex<Pending>,
}

impl Store {
    /// Open the IMAP/SMTP profile's draft, or a distinct offline draft.
    pub fn open(data_dir: &Path, imap: Option<&str>, smtp: Option<&str>) -> Result<(Self, Fields)> {
        let identity = serde_json::to_vec(&(imap, smtp))?;
        let key = format!("{:x}", Sha256::digest(identity));
        let file = File::new(data_dir.join("drafts").join(format!("{key}.json")));
        let expected = file.read()?;
        let fields = match expected.as_deref() {
            Some(bytes) => serde_json::from_slice::<Option<Fields>>(bytes)
                .with_context(|| format!("Read draft {}", file.path().display()))?
                .unwrap_or_default(),
            None => Fields::default(),
        };
        Ok((
            Self {
                disk: Mutex::new(Disk {
                    file,
                    expected,
                    revision: 0,
                }),
                pending: Mutex::default(),
            },
            fields,
        ))
    }

    /// Enqueue the latest edit. A true return value starts one background drain.
    pub fn queue(&self, revision: u64, fields: Fields) -> bool {
        let mut pending = self.pending.lock().expect("draft queue poisoned");
        pending.latest = Some((revision, fields));
        !std::mem::replace(&mut pending.writing, true)
    }

    pub fn drain(&self) -> Result<()> {
        let mut result = Ok(());
        loop {
            let next = {
                let mut pending = self.pending.lock().expect("draft queue poisoned");
                let Some(next) = pending.latest.take() else {
                    pending.writing = false;
                    return result;
                };
                next
            };
            result = self.save(next.0, &next.1);
        }
    }

    pub fn save(&self, revision: u64, fields: &Fields) -> Result<()> {
        let mut disk = self.disk.lock().expect("draft store poisoned");
        if revision > disk.revision {
            disk.replace((!fields.is_empty()).then_some(fields))?;
            disk.revision = revision;
        }
        Ok(())
    }

    /// An SMTP success may clear only the version that was submitted. The null
    /// record removes the contents while retaining the file's atomic-write guard.
    pub fn sent(&self, revision: u64) -> Result<()> {
        let mut disk = self.disk.lock().expect("draft store poisoned");
        if revision == disk.revision {
            disk.replace(None)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
