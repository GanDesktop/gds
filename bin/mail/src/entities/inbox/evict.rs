//! Keep header-only reading and search available after dropping an original message.
use super::{Store, normalized_folder};
use anyhow::{Context, Result};
use rusqlite::{TransactionBehavior, params};

pub(super) fn retained_headers(raw: &[u8], previous: &[u8]) -> Result<Vec<u8>> {
    let source = match mailparse::parse_headers(raw) {
        Ok((headers, _)) => headers,
        Err(_) if !previous.is_empty() => return Ok(previous.to_vec()),
        Err(error) => return Err(error.into()),
    };
    let fields = [
        "Date",
        "From",
        "To",
        "Cc",
        "Subject",
        "Reply-To",
        "Message-ID",
        "References",
        "In-Reply-To",
    ];
    let mut kept: Vec<_> = source
        .into_iter()
        .filter(|h| {
            fields
                .iter()
                .any(|name| h.get_key_raw().eq_ignore_ascii_case(name.as_bytes()))
        })
        .collect();
    if !previous.is_empty()
        && let Ok((saved, _)) = mailparse::parse_headers(previous)
    {
        let extra: Vec<_> = saved
            .into_iter()
            .filter(|h| {
                !kept
                    .iter()
                    .any(|r| r.get_key_raw().eq_ignore_ascii_case(h.get_key_raw()))
            })
            .collect();
        kept.extend(extra);
    }
    let mut envelope = Vec::new();
    for header in kept {
        envelope.extend_from_slice(header.get_key_raw());
        envelope.extend_from_slice(b": ");
        envelope.extend_from_slice(header.get_value_raw());
        envelope.extend_from_slice(b"\r\n");
    }
    envelope.extend_from_slice(b"\r\n");
    Ok(envelope)
}

impl Store {
    pub(crate) fn purge_received(&mut self, account: &str) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        super::conversation::purge(&tx, account)?;
        for table in [
            "mail_local_labels",
            "mail_label_colors",
            "gmail_letters",
            "mail_rule_previews",
            "mail_rule_runs",
            "mail_rules",
            "mail_junk_training",
            "mail_junk_arrivals",
            "mail_junk_quarantine",
            "mail_junk_settings",
            "mail_junk_allow",
        ] {
            tx.execute(&format!("DELETE FROM {table} WHERE account=?"), [account])?;
        }
        tx.execute("DELETE FROM imap_sync_receipts WHERE account=?1", [account])?;
        tx.execute(
            "DELETE FROM imap_sync_preferences WHERE account=?1",
            [account],
        )?;
        tx.execute(
            "DELETE FROM imap_download_policy WHERE account=?1",
            [account],
        )?;
        tx.execute("DELETE FROM imap_actions WHERE account=?1", [account])?;
        tx.execute("DELETE FROM imap_folders WHERE account=?1", [account])?;
        tx.execute("DELETE FROM imap_mailboxes WHERE account=?1", [account])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn evict_bodies(&mut self, account: &str, folder: &str) -> Result<usize> {
        let folder = normalized_folder(account, folder)?;
        anyhow::ensure!(
            !self.download_settings(account, folder)?.effective.pin,
            "Unpin this folder before clearing downloaded mail"
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Version 1 stored its entire envelope inside the MIME. Older header subsets
        // also omitted References and In-Reply-To. Recover these before evicting bodies.
        let legacy = tx.prepare(
            "SELECT h.uid FROM imap_headers h JOIN imap_messages m USING(account,folder,uid_validity,uid)
             WHERE h.account=? AND h.folder=? AND (
                length(h.header)=0 OR EXISTS (
                    SELECT 1 FROM (SELECT 'references:' AS field UNION ALL SELECT 'in-reply-to:') fields
                    WHERE instr(lower(CAST(substr(m.raw,1,131072) AS TEXT)), fields.field)>0
                      AND instr(lower(CAST(h.header AS TEXT)), fields.field)=0
                )
             ) ORDER BY h.uid"
        )?.query_map(params![account,folder], |r|r.get(0))?.collect::<rusqlite::Result<Vec<u32>>>()?;
        for uid in legacy {
            let (raw,previous) = tx
                .query_row(
                    "SELECT CASE WHEN length(header)=0 THEN raw ELSE substr(raw,1,131072) END, header
                     FROM imap_messages JOIN imap_headers USING(account,folder,uid_validity,uid)
                     WHERE account=? AND folder=? AND uid=?",
                    params![account, folder, uid],
                    |r| Ok((r.get::<_, Vec<u8>>(0)?,r.get::<_,Vec<u8>>(1)?)),
                )
                .with_context(|| {
                    format!("Original message {uid} needed to recover saved headers")
                })?;
            let envelope = retained_headers(&raw, &previous)
                .with_context(|| format!("Could not retain headers for UID {uid}"))?;
            tx.execute(
                "UPDATE imap_headers SET header=? WHERE account=? AND folder=? AND uid=?",
                params![envelope, account, folder, uid],
            )?;
        }
        tx.execute(
            "DELETE FROM imap_download_scans WHERE account=? AND folder=?",
            params![account, folder],
        )?;
        let removed = tx.execute(
            "DELETE FROM imap_messages WHERE account=? AND folder=?",
            params![account, folder],
        )?;
        tx.commit()?;
        Ok(removed)
    }
}
