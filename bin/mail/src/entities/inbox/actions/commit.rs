use super::*;

impl Store {
    pub(crate) fn finish_action(
        &mut self,
        account: &str,
        entry: &Entry,
        result: &Outcome,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if result.state == State::Applied {
            if matches!(entry.action, Action::Move(_)) {
                tx.execute("UPDATE mail_junk_quarantine SET expires=unixepoch()+2592000 WHERE account=? AND action_id=?", params![account, entry.id])?;
            }
            match &entry.action {
                Action::Label(scope, name, apply) => {
                    if result.local_only {
                        labels::local(
                            &tx,
                            account,
                            &entry.folder,
                            entry.epoch,
                            entry.uid,
                            name,
                            *apply,
                        )?;
                        labels::fallback_color(&tx, account, *scope, name)?;
                    } else if *scope == Scope::Keyword {
                        let flags = result
                            .flags
                            .as_ref()
                            .context("Missing acknowledged keywords")?;
                        tx.execute("UPDATE imap_headers SET flags=? WHERE account=? AND folder=? AND uid_validity=? AND uid=?",
                            params![serde_json::to_string(flags)?,account,entry.folder,entry.epoch,entry.uid])?;
                    } else if *scope == Scope::Gmail {
                        let data = result
                            .gmail
                            .clone()
                            .context("Missing acknowledged Gmail labels")?;
                        labels::ingest(
                            &tx,
                            account,
                            &entry.folder,
                            entry.epoch,
                            None,
                            &[(entry.uid, data)].into_iter().collect(),
                        )?;
                    }
                }
                Action::Seen(_) | Action::Star(_) => {
                    let flags = result
                        .flags
                        .as_ref()
                        .context("Missing acknowledged IMAP flags")?;
                    tx.execute("UPDATE imap_headers SET flags=? WHERE account=? AND folder=? AND uid_validity=? AND uid=?",
                        params![serde_json::to_string(flags)?,account,entry.folder,entry.epoch,entry.uid])?;
                }
                _ => {
                    if !matches!(entry.action, Action::Purge | Action::EmptyTrash) {
                        let target = entry
                            .target
                            .as_ref()
                            .context("Missing destination folder")?;
                        let epoch = result.target_epoch.context("Missing COPYUID generation")?;
                        let uid = result
                            .target_uid
                            .context("Missing COPYUID message identity")?;
                        let count = result.target_count.context("Missing destination count")?;
                        tx.execute("DELETE FROM imap_folders WHERE account=? AND folder=? AND uid_validity<>?",params![account,target,epoch])?;
                        tx.execute("INSERT INTO imap_folders(account,folder,uid_validity,server_count) VALUES(?,?,?,?)
                            ON CONFLICT(account,folder) DO UPDATE SET server_count=excluded.server_count",params![account,target,epoch,count])?;
                        // Preserve only bytes the client already held for this exact source.
                        tx.execute("INSERT OR IGNORE INTO imap_headers SELECT account,?1,?2,?3,header,size,flags FROM imap_headers
                            WHERE account=?4 AND folder=?5 AND uid_validity=?6 AND uid=?7",
                            params![target,epoch,uid,account,entry.folder,entry.epoch,entry.uid])?;
                        tx.execute("UPDATE imap_memberships AS dest SET local_id=src.local_id
                            FROM imap_memberships src
                            WHERE (dest.account,dest.folder,dest.uid_validity,dest.uid)=(?4,?1,?2,?3)
                            AND (src.account,src.folder,src.uid_validity,src.uid)=(?4,?5,?6,?7)",
                            params![target,epoch,uid,account,entry.folder,entry.epoch,entry.uid])?;
                        if matches!(entry.action, Action::Move(_)) {
                            tx.execute("UPDATE mail_reminders SET folder=?1,epoch=?2,uid=?3 WHERE account=?4 AND folder=?5 AND epoch=?6 AND uid=?7",
                                params![target,epoch,uid,account,entry.folder,entry.epoch,entry.uid])?;
                        }
                        if let Some(flags) = &result.flags {
                            tx.execute("UPDATE imap_headers SET flags=? WHERE account=? AND folder=? AND uid_validity=? AND uid=?",
                                params![serde_json::to_string(flags)?,account,target,epoch,uid])?;
                        }
                        tx.execute("INSERT OR IGNORE INTO imap_messages SELECT account,?1,?2,?3,raw FROM imap_messages
                            WHERE account=?4 AND folder=?5 AND uid_validity=?6 AND uid=?7",
                            params![target,epoch,uid,account,entry.folder,entry.epoch,entry.uid])?;
                    }
                    if matches!(entry.action, Action::GmailArchive(_)) {
                        commit_gmail_archive(&tx, account, entry, result)?;
                    } else if !matches!(entry.action, Action::Copy(_)) {
                        let args = params![account, entry.folder, entry.epoch, entry.uid];
                        tx.execute("DELETE FROM imap_messages WHERE account=? AND folder=? AND uid_validity=? AND uid=?",args)?;
                        let removed=tx.execute("DELETE FROM imap_headers WHERE account=? AND folder=? AND uid_validity=? AND uid=?",args)?;
                        if removed != 0 {
                            tx.execute("UPDATE imap_folders SET server_count=max(server_count-1,0) WHERE account=? AND folder=? AND uid_validity=?",
                                params![account,entry.folder,entry.epoch])?;
                        }
                    }
                }
            }
        }
        ensure!(tx.execute("UPDATE imap_actions SET state=?,detail=?,target_epoch=coalesce(?,target_epoch),target_uid=?,gmail_verify_only=?
            WHERE id=? AND account=? AND state='dispatching'",params![result.state.name(),result.detail,result.target_epoch,result.target_uid,result.gmail_verify_only,entry.id,account])?==1,
            "Mail action changed before its acknowledgement");
        tx.commit()?;
        Ok(())
    }
}

/// All Mail and custom labels are memberships of the same Gmail object.
fn commit_gmail_archive(
    tx: &rusqlite::Transaction<'_>,
    account: &str,
    entry: &Entry,
    result: &Outcome,
) -> Result<()> {
    let target = entry.target.as_deref().context("Missing All Mail folder")?;
    let epoch = result.target_epoch.context("Missing All Mail generation")?;
    let uid = result.target_uid.context("Missing All Mail UID")?;
    let gmail = result
        .gmail
        .clone()
        .context("Missing Gmail labels after archive")?;
    ensure!(
        Some(&gmail.msgid) == entry.gmail_msgid.as_ref()
            && !gmail
                .labels
                .iter()
                .any(|l| l.eq_ignore_ascii_case(r"\Inbox")),
        "Gmail did not confirm the archived message identity"
    );
    let mut query = tx.prepare("SELECT m.uid_validity,m.uid FROM imap_memberships m JOIN gmail_letters g USING(account,local_id)
        WHERE m.account=? AND m.folder='INBOX' AND g.msgid=?")?;
    let inbox = query
        .query_map(params![account, entry.gmail_msgid], |row| {
            Ok((row.get::<_, u32>(0)?, row.get::<_, u32>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (source_epoch, source_uid) in inbox {
        let transfer = params![account, target, epoch, uid, source_epoch, source_uid];
        tx.execute("INSERT OR IGNORE INTO imap_headers SELECT account,?2,?3,?4,header,size,flags FROM imap_headers
            WHERE account=?1 AND folder='INBOX' AND uid_validity=?5 AND uid=?6",transfer)?;
        tx.execute(
            "INSERT OR IGNORE INTO imap_messages SELECT account,?2,?3,?4,raw FROM imap_messages
            WHERE account=?1 AND folder='INBOX' AND uid_validity=?5 AND uid=?6",
            transfer,
        )?;
        tx.execute("UPDATE mail_reminders SET folder=?1,epoch=?2,uid=?3 WHERE account=?4 AND folder='INBOX' AND epoch=?5 AND uid=?6",
            params![target,epoch,uid,account,source_epoch,source_uid])?;
        let args = params![account, source_epoch, source_uid];
        tx.execute("DELETE FROM imap_messages WHERE account=? AND folder='INBOX' AND uid_validity=? AND uid=?",args)?;
        let removed = tx.execute("DELETE FROM imap_headers WHERE account=? AND folder='INBOX' AND uid_validity=? AND uid=?",args)?;
        if removed != 0 {
            tx.execute("UPDATE imap_folders SET server_count=max(server_count-1,0) WHERE account=? AND folder='INBOX' AND uid_validity=?",params![account,source_epoch])?;
        }
    }
    // The selected membership may have expired before read-only recovery completed.
    tx.execute(
        "UPDATE gmail_letters SET labels=? WHERE account=? AND msgid=?",
        params![serde_json::to_string(&gmail.labels)?, account, gmail.msgid],
    )?;
    labels::ingest(
        tx,
        account,
        target,
        epoch,
        None,
        &[(uid, gmail)].into_iter().collect(),
    )?;
    Ok(())
}

#[derive(Deserialize)]
pub(crate) struct Renamed {
    pub old: String,
    pub new: String,
    pub epoch: u32,
}

impl Store {
    /// IMAP RENAME preserves cached originals only when the server confirms the
    /// exact previous generation at the new path. This also covers renamed children.
    pub(crate) fn record_renames(&mut self, account: &str, changed: &[Renamed]) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for name in changed {
            let args = params![account, name.old, name.new, name.epoch];
            let known:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM imap_folders WHERE account=?1 AND folder=?2 AND uid_validity=?4)",
                args,|r|r.get(0))?;
            // An unvisited folder may only be known by name when it was queued.
            // A confirmed rename supplies its generation as well as its current path.
            tx.execute(
                "UPDATE imap_actions SET target=?3,target_epoch=?4 WHERE account=?1 AND target=?2
                AND kind IN ('copy','move','trash','restore') AND target_epoch IS NULL AND state IN ('pending','failed')",
                args,
            )?;
            tx.execute("UPDATE OR REPLACE imap_download_policy SET folder=?3 WHERE account=?1 AND folder=?2",
                params![account,name.old,name.new])?;
            if !known {
                continue;
            }
            tx.execute(
                "DELETE FROM imap_folders WHERE account=?1 AND folder=?3 AND uid_validity<>?4",
                args,
            )?;
            tx.execute("INSERT OR IGNORE INTO imap_folders(account,folder,uid_validity,server_count,earliest_uid,synced_through_uid)
                SELECT account,?3,uid_validity,server_count,earliest_uid,synced_through_uid FROM imap_folders
                WHERE account=?1 AND folder=?2 AND uid_validity=?4",args)?;
            tx.execute("INSERT OR REPLACE INTO imap_label_policy SELECT account,?3,epoch,gmail,writable,permanent FROM imap_label_policy WHERE account=?1 AND folder=?2 AND epoch=?4",args)?;
            tx.execute("INSERT OR IGNORE INTO imap_headers SELECT account,?3,uid_validity,uid,header,size,flags
                FROM imap_headers WHERE account=?1 AND folder=?2 AND uid_validity=?4",args)?;
            tx.execute(
                "INSERT OR IGNORE INTO imap_search_sparse SELECT account,?3,uid_validity,uid
                FROM imap_search_sparse WHERE account=?1 AND folder=?2 AND uid_validity=?4",
                args,
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO imap_messages SELECT account,?3,uid_validity,uid,raw
                FROM imap_messages WHERE account=?1 AND folder=?2 AND uid_validity=?4",
                args,
            )?;
            tx.execute("UPDATE imap_memberships AS dest SET local_id=src.local_id FROM imap_memberships src
                WHERE (src.account,src.folder,src.uid_validity)=(?1,?2,?4)
                AND (dest.account,dest.folder,dest.uid_validity,dest.uid)=(?1,?3,?4,src.uid)", args)?;
            tx.execute(
                "UPDATE mail_reminders SET folder=?3 WHERE account=?1 AND folder=?2 AND epoch=?4",
                args,
            )?;
            tx.execute("INSERT OR REPLACE INTO imap_download_cost SELECT account,?3,uid_validity,uid,body,attachment,evicted
                FROM imap_download_cost WHERE account=?1 AND folder=?2 AND uid_validity=?4",args)?;
            tx.execute(
                "UPDATE imap_actions SET folder=?3 WHERE account=?1 AND folder=?2 AND epoch=?4",
                args,
            )?;
            tx.execute("UPDATE imap_actions SET target=?3 WHERE account=?1 AND target=?2 AND target_epoch=?4",args)?;
            tx.execute(
                "DELETE FROM imap_folders WHERE account=?1 AND folder=?2 AND uid_validity=?4",
                args,
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
