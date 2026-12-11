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
    assert_eq!(db.complete_sync("a", "inbox", true, true)?.new, 0);
    arrived(&db, 11, "read", None, true)?;
    arrived(&db, 12, "new", None, false)?;
    assert_eq!(db.complete_sync("a", "INBOX", false, true)?.high, 10);
    assert_eq!(db.complete_sync("a", "INBOX", true, true)?.new, 1);
    drop(db);
    let mut db = Store::open(&path)?;
    assert_eq!(db.complete_sync("a", "INBOX", true, true)?.new, 0);
    db.db
        .execute("DELETE FROM imap_folders WHERE account='a'", [])?;
    db.db.execute("INSERT INTO imap_folders(account,folder,uid_validity,server_count) VALUES('a','INBOX',49,1)", [])?;
    arrived(&db, 99, "after-reset", None, false)?;
    assert_eq!(db.complete_sync("a", "INBOX", true, true)?.new, 0);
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
    assert_eq!(db.complete_sync("a", "INBOX", true, true)?.new, 0);
    arrived(&db, 3, "quiet-reply", Some("muted"), false)?;
    arrived(&db, 4, "watched-reply", Some("watched"), false)?;
    arrived(&db, 5, "ordinary", None, false)?;
    arrived(&db, 6, "ordinary", None, false)?;
    assert_eq!(db.complete_sync("a", "INBOX", true, true)?.new, 1);
    assert_eq!(db.conversation_notices("a")?.len(), 1);
    assert!(db.conversation_notices("a")?.is_empty());
    Ok(())
}

#[test]
fn desktop_notifications_merge_replay_and_route_only_to_the_original_epoch() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("cache.db");
    let mut store = Store::open(&path)?;
    store.db.execute("INSERT INTO imap_folders(account,folder,uid_validity,server_count) VALUES('a','INBOX',7,0)",[])?;
    arrived(&store, 1, "before", None, false)?;
    store.complete_sync("a", "INBOX", true, true)?;
    assert!(store.claim_notices()?.is_empty());
    arrived(&store, 2, "one", None, false)?;
    store.complete_sync("a", "INBOX", true, true)?;
    arrived(&store, 3, "two", None, false)?;
    arrived(&store, 4, "already-read", None, true)?;
    store.complete_sync("a", "INBOX", true, true)?;
    arrived(&store, 6, "muted-account-arrival", None, false)?;
    assert_eq!(store.complete_sync("a", "INBOX", true, false)?.new, 1);
    let group = store.claim_notices()?.remove(0);
    assert_eq!(
        (group.count, group.target.epoch, group.target.uid),
        (2, 7, 3)
    );
    let mut second = Store::open(&path)?;
    assert!(second.claim_notices()?.is_empty());
    assert_eq!(
        second.notice_target(group.token)?,
        Some(group.target.clone())
    );
    // A definite desktop rejection restores the pending count just once.
    arrived(&store, 7, "later", None, false)?;
    store.complete_sync("a", "INBOX", true, true)?;
    second.retry_notice(&group)?;
    second.retry_notice(&group)?;
    let retry = second.claim_notices()?.remove(0);
    assert_eq!((retry.count, retry.target.uid), (3, 7));
    // Process exit before a notification daemon replies: a replacement publisher recovers it.
    store.recover_notices()?;
    let recovered = second.claim_notices()?.remove(0);
    assert_eq!(recovered.target, retry.target);
    assert_eq!(recovered.count, 3);
    second.complete_notice(recovered.token)?;
    store.recover_notices()?;
    assert!(second.claim_notices()?.is_empty());
    assert!(store.notice_target(group.token)?.is_none());
    store.db.execute(
        "DELETE FROM imap_folders WHERE account='a' AND folder='INBOX'",
        [],
    )?;
    store.db.execute("INSERT INTO imap_folders(account,folder,uid_validity,server_count) VALUES('a','INBOX',8,0)",[])?;
    arrived(&store, 7, "another-message-reuses-the-old-uid", None, false)?;
    store.complete_sync("a", "INBOX", true, true)?;
    assert!(second.notice_target(retry.token)?.is_none());
    assert!(second.claim_notices()?.is_empty());
    Ok(())
}
