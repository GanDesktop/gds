use super::*;
use crate::entities::inbox::listing::{Order, Position};

fn visible(db: &mut Store, position: Position) -> Result<(Vec<u32>, usize, Option<u32>)> {
    let (page, range) = db
        .ordered_page("a", "INBOX", Order::default(), position, 2)?
        .unwrap();
    Ok((
        page.items.into_iter().map(|r| r.uid).collect(),
        range.total,
        range.remote_before,
    ))
}

#[test]
fn snoozes_rank_across_pages_without_creating_history_and_explicit_search_can_open_them()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(&dir.path().join("inbox.sqlite3"))?;
    db.db.execute("INSERT INTO imap_folders(account,folder,uid_validity,server_count,earliest_uid) VALUES('a','INBOX',7,4,1)",[])?;
    for uid in 1..=4 {
        let header =
            format!("Subject: Letter {uid}\r\nMessage-ID: <{uid}@local>\r\n\r\n").into_bytes();
        db.db.execute(
            "INSERT INTO imap_headers VALUES('a','INBOX',7,?,?,0,'[]')",
            params![uid, header],
        )?;
    }
    let at = |uid| Location {
        folder: "inbox".into(),
        epoch: 7,
        uid,
    };
    let due = chrono::Utc::now().timestamp() + 7200;
    db.set_reminder("a", &at(2), Kind::Later, due, None)?;
    db.set_reminder("a", &at(4), Kind::Later, due, None)?;
    assert_eq!(
        visible(&mut db, Position::default())?,
        (vec![3, 1], 2, None)
    );
    let locate = Position {
        start: 0,
        anchor: Some((7, 2)),
        require_anchor: true,
    };
    assert_eq!(visible(&mut db, locate)?, (vec![3, 2], 3, None));
    assert_eq!(db.service_reminders("a", due)?.0.len(), 2);
    assert_eq!(
        visible(&mut db, Position::default())?,
        (vec![4, 3], 4, None)
    );
    Ok(())
}

#[test]
fn compare_and_set_cannot_replace_a_changed_or_dismissed_reminder() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("db");
    let mut first = Store::open(&path)?;
    first.db.execute("INSERT INTO imap_folders(account,folder,uid_validity,server_count) VALUES('a','INBOX',7,1)",[])?;
    first.db.execute(
        "INSERT INTO imap_headers VALUES('a','INBOX',7,4,?,0,'[]')",
        [b"Message-ID: <msg@local>\r\nSubject: Original\r\n\r\n".as_slice()],
    )?;
    let at = Location {
        folder: "INBOX".into(),
        epoch: 7,
        uid: 4,
    };
    let due = chrono::Utc::now().timestamp() + 3600;
    let old = first.set_reminder("a", &at, Kind::Later, due, None)?;
    let mut second = Store::open(&path)?;
    let new = second.set_reminder("a", &at, Kind::FollowUp, due + 60, Some(&old))?;
    assert!(
        first
            .set_reminder("a", &at, Kind::Later, due + 90, Some(&old))
            .is_err()
    );
    let item = first.reminders("a")?.pop().unwrap();
    assert_eq!((item.revision.as_str(), item.due), (new.as_str(), due + 60));
    second.dismiss_reminder("a", &new)?;
    assert!(
        first
            .set_reminder("a", &at, Kind::Later, due + 120, Some(&new))
            .is_err()
    );
    assert!(first.reminders("a")?.is_empty());
    Ok(())
}
#[test]
fn list_removes_followups_after_a_new_reply_without_consuming_due_notifications() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(&dir.path().join("db"))?;
    db.db.execute("INSERT INTO imap_folders(account,folder,uid_validity,server_count) VALUES('a','INBOX',7,3)",[])?;
    let insert = |db: &Store, uid: i64, headers: &[u8]| -> Result<()> {
        db.db.execute(
            "INSERT INTO imap_headers VALUES('a','INBOX',7,?,?,0,'[]')",
            params![uid, headers],
        )?;
        Ok(())
    };
    insert(
        &db,
        1,
        b"Subject: Parent\r\nMessage-ID: <parent@local>\r\n\r\n",
    )?;
    insert(
        &db,
        2,
        b"Subject: Other\r\nMessage-ID: <other@local>\r\n\r\n",
    )?;
    let loc = |uid| Location {
        folder: "INBOX".into(),
        epoch: 7,
        uid,
    };
    let due = chrono::Utc::now().timestamp() + 3600;
    db.set_reminder("a", &loc(1), Kind::FollowUp, due, None)?;
    let alert = db.set_reminder("a", &loc(2), Kind::Later, due, None)?;
    db.db.execute(
        "UPDATE mail_reminders SET due=unixepoch()-1 WHERE revision=?",
        [&alert],
    )?;
    insert(
        &db,
        3,
        b"Subject: Reply\r\nMessage-ID: <fresh@local>\r\nIn-Reply-To: <parent@local>\r\n\r\n",
    )?;
    let list = db.reminders("a")?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].revision, alert);
    assert!(!list[0].notified);
    let (claims, _) = db.service_reminders("a", due)?;
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0].revision, alert);
    assert!(db.service_reminders("a", due)?.0.is_empty());
    Ok(())
}
