use super::{Body, Header, Store, Update};
use anyhow::{Result, ensure};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RawMessage {
    pub uid: u32,
    pub raw: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub uid_validity: u32,
    pub mailbox_count: u32,
    pub messages: Vec<RawMessage>,
}

impl Store {
    // Provide old and new fixture producers the same production reconciliation path.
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
