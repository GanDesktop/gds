use super::*;

fn header(uid: u32, subject: &str, sender: &str, day: u32) -> Vec<u8> {
    format!("From: {sender}\r\nSubject: {subject}\r\nDate: {day} Mar 2025 12:00:00 +0000\r\nMessage-ID: <{uid}@example.test>\r\n\r\n").into_bytes()
}

#[test]
fn ranks_all_cached_headers_keeps_identity_and_separates_remote_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut store = Store::open(&tmp.path().join("mail.sqlite3"))?;
    store.db.execute("INSERT INTO imap_folders(account,folder,uid_validity,server_count,earliest_uid) VALUES ('a','INBOX',7,25,1)",[])?;
    for (uid, subject, sender, day) in [
        (10, "zulu", "Desk <b@example.test>", 1),
        (11, "alpha", "Desk <a@example.test>", 4),
        (12, "alpha", "Zed <a@example.test>", 3),
        (13, "=?utf-8?B?5Lit5paH?=", "Ada <c@example.test>", 2),
    ] {
        store.db.execute(
            "INSERT INTO imap_headers VALUES ('a','INBOX',7,?,?,0,'[]')",
            params![uid, header(uid, subject, sender, day)],
        )?;
    }
    let date = Order::default();
    let subject = date.choose(Column::Subject);
    let senders = date.choose(Column::Sender);
    let locate = Position {
        start: 0,
        anchor: Some((7, 13)),
        require_anchor: true,
    };
    let read = |s: &mut Store, order, pos| -> Result<(Vec<u32>, Range)> {
        let (page, range) = s.ordered_page("a", "inbox", order, pos, 2)?.unwrap();
        Ok((page.items.into_iter().map(|m| m.uid).collect(), range))
    };
    let (ids, range) = read(&mut store, date, Position::default())?;
    assert_eq!(ids, [11, 12]);
    assert_eq!(
        (range.start, range.total, range.remote_before),
        (0, 4, Some(10))
    );
    assert_eq!(read(&mut store, subject, Position::default())?.0, [11, 12]);
    assert_eq!(read(&mut store, subject, locate)?.0, [10, 13]);
    assert_eq!(
        read(
            &mut store,
            subject.choose(Column::Subject),
            Position::default()
        )?
        .0,
        [13, 10]
    );
    assert_eq!(read(&mut store, senders, locate)?.0, [13, 11]);
    assert_eq!(
        read(
            &mut store,
            senders,
            Position {
                start: 2,
                ..Default::default()
            }
        )?
        .0,
        [10, 12]
    );
    store.db.execute(
        "UPDATE imap_headers SET header=? WHERE uid=13",
        [header(13, "Aaron", "Ada <c@example.test>", 2)],
    )?;
    assert_eq!(read(&mut store, subject, locate)?.0, [13, 11]);
    assert!(
        read(
            &mut store,
            subject,
            Position {
                anchor: Some((8, 13)),
                ..locate
            }
        )
        .is_err()
    );
    store
        .db
        .execute("DELETE FROM imap_headers WHERE uid=13", [])?;
    assert!(read(&mut store, subject, locate).is_err());
    assert_eq!(
        read(
            &mut store,
            subject,
            Position {
                start: 1000,
                ..Default::default()
            }
        )?
        .0,
        [10]
    );
    Ok(())
}

#[test]
fn legacy_original_headers_sort_after_upgrade_and_refresh_independently() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("legacy.sqlite3");
    let conn = rusqlite::Connection::open(&path)?;
    conn.execute_batch(include_str!("../schema.sql"))?;
    for account in ["legacy", "other"] {
        conn.execute("INSERT INTO imap_folders VALUES(?,'INBOX',1,2)", [account])?;
        for (uid, label) in [(1, "Zulu"), (2, "Beta")] {
            conn.execute(
                "INSERT INTO imap_messages VALUES(?,'INBOX',1,?,?)",
                params![
                    account,
                    uid,
                    header(uid, label, "Legacy <a@example.test>", 1)
                ],
            )?;
        }
    }
    drop(conn);
    let mut store = Store::open(&path)?;
    let order = Order::default().choose(Column::Subject);
    let first = |store: &mut Store, account: &str| -> Result<u32> {
        let (page, range) = store
            .ordered_page(account, "INBOX", order, Position::default(), 1)?
            .unwrap();
        assert_eq!(range.total, 2);
        assert!(page.items[0].complete);
        Ok(page.items[0].uid)
    };
    assert_eq!(first(&mut store, "legacy")?, 2);
    store.db.execute(
        "UPDATE imap_messages SET raw=? WHERE account='legacy' AND uid=1",
        [header(1, "Aaron", "Legacy <a@example.test>", 1)],
    )?;
    assert_eq!(first(&mut store, "legacy")?, 1);
    assert_eq!(first(&mut store, "other")?, 2);
    Ok(())
}
