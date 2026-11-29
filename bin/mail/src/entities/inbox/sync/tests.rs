use super::*;
use crate::entities::inbox::conversation::OptionKind;

fn arrived(db: &Store, uid: u32, id: &str, parent: Option<&str>, seen: bool) -> Result<()> {
    let refs = parent
        .map(|s| format!("References: <{s}@test.invalid>\r\n"))
        .unwrap_or_default();
    let header = format!("Subject: {id}\r\nMessage-ID: <{id}@test.invalid>\r\n{refs}\r\n");
    let flags = if seen { r#"["\\Seen"]"# } else { "[]" };
    db.db.execute(
        "INSERT INTO imap_headers(account,folder,uid_validity,uid,header,size,flags)
         SELECT account,folder,uid_validity,?1,?2,?3,?4 FROM imap_folders WHERE account='a' AND folder='INBOX'",
        params![uid, header.as_bytes(), i64::try_from(header.len())?, flags],
    )?;
    db.db.execute(
        "UPDATE imap_folders SET synced_through_uid=max(coalesce(synced_through_uid,0),?)",
        [uid],
    )?;
    Ok(())
}

#[test]
fn old_seen_replayed_and_replaced_epoch_do_not_issue_new_notices() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("cache.db");
    let mut db = Store::open(&path)?;
    db.db.execute("INSERT INTO imap_folders(account,folder,uid_validity,server_count) VALUES('a','INBOX',48,99)", [])?;
    arrived(&db, 10, "old", None, false)?;
    assert_eq!(db.complete_sync("a", "inbox", true)?.new, 0);
    arrived(&db, 11, "read", None, true)?;
    arrived(&db, 12, "new", None, false)?;
    assert_eq!(db.complete_sync("a", "INBOX", false)?.high, 10);
    assert_eq!(db.complete_sync("a", "INBOX", true)?.new, 1);
    drop(db);
    let mut db = Store::open(&path)?;
    assert_eq!(db.complete_sync("a", "INBOX", true)?.new, 0);
    db.db
        .execute("DELETE FROM imap_folders WHERE account='a'", [])?;
    db.db.execute("INSERT INTO imap_folders(account,folder,uid_validity,server_count) VALUES('a','INBOX',49,1)", [])?;
    arrived(&db, 99, "after-reset", None, false)?;
    assert_eq!(db.complete_sync("a", "INBOX", true)?.new, 0);
    Ok(())
}

#[test]
fn ordinary_arrivals_exclude_watched_and_muted_threads() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut db = Store::open(&temp.path().join("cache.db"))?;
    db.db.execute("INSERT INTO imap_folders(account,folder,uid_validity,server_count) VALUES('a','INBOX',48,99)", [])?;
    arrived(&db, 1, "muted", None, false)?;
    arrived(&db, 2, "watched", None, false)?;
    db.prepare_conversations("a")?;
    db.set_conversation_option("a", "id:muted@test.invalid", OptionKind::Muted, true)?;
    db.set_conversation_option("a", "id:watched@test.invalid", OptionKind::Watched, true)?;
    assert_eq!(db.complete_sync("a", "INBOX", true)?.new, 0);
    arrived(&db, 3, "quiet-reply", Some("muted"), false)?;
    arrived(&db, 4, "watched-reply", Some("watched"), false)?;
    arrived(&db, 5, "ordinary", None, false)?;
    arrived(&db, 6, "ordinary", None, false)?;
    assert_eq!(db.complete_sync("a", "INBOX", true)?.new, 1);
    assert_eq!(db.conversation_notices("a")?.len(), 1);
    assert!(db.conversation_notices("a")?.is_empty());
    Ok(())
}
