//! Keep header-only reading and search available after dropping an original message.
use super::{Store, normalized_folder};
use anyhow::{Context, Result};
use rusqlite::{TransactionBehavior, params};

fn retained_headers(raw: &[u8]) -> Result<Vec<u8>> {
    let (headers, _) = mailparse::parse_headers(raw)?;
    let mut envelope = Vec::new();
    for header in headers {
        if [
            "Date",
            "From",
            "To",
            "Cc",
            "Subject",
            "Reply-To",
            "Message-ID",
        ]
        .iter()
        .any(|name| header.get_key_raw().eq_ignore_ascii_case(name.as_bytes()))
        {
            envelope.extend_from_slice(header.get_key_raw());
            envelope.extend_from_slice(b": ");
            envelope.extend_from_slice(header.get_value_raw());
            envelope.extend_from_slice(b"\r\n");
        }
    }
    envelope.extend_from_slice(b"\r\n");
    Ok(envelope)
}

impl Store {
    pub(crate) fn purge_received(&mut self, account: &str) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM imap_folders WHERE account=?1", [account])?;
        tx.execute("DELETE FROM imap_mailboxes WHERE account=?1", [account])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn evict_bodies(&mut self, account: &str, folder: &str) -> Result<usize> {
        let folder = normalized_folder(account, folder)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Version-1 mail kept the envelope only inside the MIME. Read these messages
        // individually to avoid loading the entire archive into memory.
        let legacy = tx.prepare(
            "SELECT h.uid FROM imap_headers h JOIN imap_messages m USING(account,folder,uid_validity,uid)
             WHERE h.account=? AND h.folder=? AND length(h.header)=0 ORDER BY h.uid"
        )?.query_map(params![account,folder], |r|r.get(0))?.collect::<rusqlite::Result<Vec<u32>>>()?;
        for uid in legacy {
            let envelope = tx
                .query_row(
                    "SELECT raw FROM imap_messages WHERE account=? AND folder=? AND uid=?",
                    params![account, folder, uid],
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .with_context(|| {
                    format!("Original message {uid} needed to recover saved headers")
                })?;
            let envelope = retained_headers(&envelope)
                .with_context(|| format!("Could not retain headers for UID {uid}"))?;
            tx.execute(
                "UPDATE imap_headers SET header=? WHERE account=? AND folder=? AND uid=?",
                params![envelope, account, folder, uid],
            )?;
        }
        let removed = tx.execute(
            "DELETE FROM imap_messages WHERE account=? AND folder=?",
            params![account, folder],
        )?;
        tx.commit()?;
        Ok(removed)
    }
}
