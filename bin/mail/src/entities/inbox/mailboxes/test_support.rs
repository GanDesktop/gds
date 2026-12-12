use super::{Body, Header, Store, Update};
use anyhow::Result;
#[cfg(test)]
use anyhow::ensure;

#[cfg(feature = "mail-e2e")]
pub(crate) struct SeedMessage {
    pub uid: u32,
    pub header: Vec<u8>,
    pub raw: Option<Vec<u8>>,
    pub flags: Vec<String>,
}

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RawMessage {
    pub uid: u32,
    pub raw: Vec<u8>,
}

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub uid_validity: u32,
    pub mailbox_count: u32,
    pub messages: Vec<RawMessage>,
}

impl Store {
    #[cfg(feature = "mail-e2e")]
    pub(crate) fn seed_folder(
        &mut self,
        account: &str,
        folder: &str,
        epoch: u32,
        messages: &[SeedMessage],
    ) -> Result<()> {
        let count = u32::try_from(messages.len())?;
        let mut headers = Vec::with_capacity(messages.len());
        let mut bodies = Vec::new();
        for msg in messages {
            let size = msg.raw.as_ref().map_or(msg.header.len(), Vec::len);
            headers.push(Header {
                uid: msg.uid,
                object_identity: None,
                object_revision: None,
                header: msg.header.clone(),
                size: u32::try_from(size)?,
                flags: msg.flags.clone(),
            });
            if let Some(raw) = &msg.raw {
                bodies.push(Body {
                    uid: msg.uid,
                    raw: raw.clone(),
                });
            }
        }
        self.apply_update(
            account,
            folder,
            &Update {
                label_policy: None,
                gmail: Default::default(),
                epoch,
                count,
                older: false,
                checkpoint: None,
                catch_up: None,
                page_uids: messages.iter().map(|m| m.uid).collect(),
                flags: Default::default(),
                deleted: vec![],
                headers,
                bodies,
            },
        )
    }

    // Provide old and new fixture producers the same production reconciliation path.
    #[cfg(test)]
    pub(crate) fn apply_page(
        &mut self,
        account: &str,
        folder: &str,
        epoch: u32,
        count: u32,
        messages: &[RawMessage],
    ) -> Result<()> {
        ensure!(
            messages.len() <= count as usize,
            "Page exceeded server count"
        );
        let headers = messages
            .iter()
            .map(|m| Header {
                uid: m.uid,
                object_identity: None,
                object_revision: None,
                header: Vec::new(),
                size: m.raw.len() as u32,
                flags: vec![],
            })
            .collect();
        let bodies = messages
            .iter()
            .map(|m| Body {
                uid: m.uid,
                raw: m.raw.clone(),
            })
            .collect();
        self.apply_update(
            account,
            folder,
            &Update {
                label_policy: None,
                gmail: Default::default(),
                epoch,
                count,
                older: true,
                checkpoint: None,
                catch_up: None,
                page_uids: vec![],
                flags: Default::default(),
                deleted: vec![],
                headers,
                bodies,
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn read(
        &self,
        account: &str,
        folder: &str,
        before: Option<u32>,
        limit: usize,
    ) -> Result<Option<Snapshot>> {
        Ok(self
            .cached_page(account, folder, before, limit)?
            .map(|p| Snapshot {
                uid_validity: p.epoch,
                mailbox_count: p.count,
                messages: p
                    .items
                    .into_iter()
                    .filter(|item| item.complete)
                    .map(|item| RawMessage {
                        uid: item.uid,
                        raw: item.raw,
                    })
                    .collect(),
            }))
    }
}
