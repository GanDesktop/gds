//! A Gmail message resource ID identifies a message only in the mailbox which accepted it.
use super::*;
use rusqlite::OptionalExtension;

fn imap_id(value: &str) -> bool {
    (1..=16).contains(&value.len())
        && value.bytes().all(|b| b.is_ascii_hexdigit())
        && value.bytes().any(|b| b != b'0')
}

pub(super) fn legacy_id(detail: &str) -> Option<&str> {
    detail
        .strip_prefix("Gmail accepted the submission (Gmail ID ")
        .and_then(|id| id.strip_suffix(')'))
        .filter(|id| imap_id(id))
}

pub(super) fn record(
    tx: &Transaction<'_>,
    sender: &str,
    item: Uuid,
    attempt: i64,
    resource_id: &str,
) -> Result<()> {
    ensure!(
        !resource_id.is_empty()
            && resource_id.len() <= 128
            && resource_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "Invalid Gmail resource ID"
    );
    ensure!(
        tx.execute(
            "INSERT INTO gmail_receipts(attempt,resource_id)
             SELECT a.id,? FROM attempts a JOIN messages m ON m.id=a.item
             WHERE a.id=? AND a.item=? AND m.account=? AND m.delivery='awaiting'
               AND a.operation='gmail_api' AND a.result='running'",
            params![resource_id, attempt, item.to_string(), sender],
        )? == 1,
        "No active Gmail submission for this message and account"
    );
    Ok(())
}

pub(super) fn lookup_id(
    db: &Connection,
    sender: &str,
    incoming: &str,
    item: Uuid,
) -> Result<Option<String>> {
    let mut stmt = db.prepare(
        "SELECT a.id,a.detail FROM attempts a JOIN messages m ON m.id=a.item
         WHERE m.account=? AND m.archive_account=? AND m.id=?
           AND a.operation='gmail_api' AND a.result='accepted' LIMIT 2",
    )?;
    let mut rows = stmt.query(params![sender, incoming, item.to_string()])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let attempt: i64 = row.get(0)?;
    let detail: String = row.get(1)?;
    if rows.next()?.is_some() {
        return Ok(None);
    }
    // The read-only observer must also work before an older queue has ever been opened for writing.
    let has_receipts: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='gmail_receipts')",
        [],
        |r| r.get(0),
    )?;
    if has_receipts
        && let Some(id) = db
            .query_row(
                "SELECT resource_id FROM gmail_receipts WHERE attempt=?",
                [attempt],
                |row| row.get::<_, String>(0),
            )
            .optional()?
    {
        return Ok(imap_id(&id).then_some(id));
    }
    Ok(legacy_id(&detail).map(str::to_owned))
}

impl Store {
    pub(crate) fn accepted_gmail_id(&self, incoming: &str, item: Uuid) -> Result<Option<String>> {
        lookup_id(&self.db, &self.account, incoming, item)
    }
}
