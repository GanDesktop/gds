use super::*;

fn add(store: &Store, account: &str, folder: &str, uid: u32, id: &str, refs: &str, seen: bool) {
    store.db.execute("INSERT OR IGNORE INTO imap_folders(account,folder,uid_validity,server_count) VALUES(?1,?2,12,100)",params![account,folder]).unwrap();
    let sender = format!("sender{uid}@test.invalid");
    let header =
        format!("From: {sender}\r\nSubject: Team meeting\r\nMessage-ID: {id}\r\n{refs}\r\n");
    let flags = if seen { r#"["\\Seen"]"# } else { "[]" };
    store.db.execute("INSERT INTO imap_headers(account, folder, uid_validity, uid, header, size, flags) VALUES(?1, ?2,12,?3,?4,?5,?6)",params![account,folder,uid,header.as_bytes(),header.len() as i64,flags]).unwrap();
}

fn thread(db: &mut Store, node: &str, visit: bool) -> Thread {
    db.prepare_conversations("work").unwrap();
    db.conversation("work", node, None, visit).unwrap().unwrap()
}

#[test]
fn missing_parent_late_arrival_cross_folder_duplicates_unread_and_account_boundaries() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("cache.db");
    let mut db = Store::open(&path).unwrap();
    add(
        &db,
        "work",
        "Sent",
        12,
        "<reply@DOMAIN.test>",
        "References: <root@domain.test>\r\n",
        true,
    );
    add(
        &db,
        "work",
        "INBOX",
        30,
        "<child@domain.test>",
        "In-Reply-To: <reply@domain.test>\r\n",
        false,
    );
    add(&db, "work", "INBOX", 31, "<other@domain.test>", "", false);
    add(
        &db,
        "home",
        "Sent",
        87,
        "<reply@domain.test>",
        "References: <different@domain.test>\r\n",
        false,
    );
    let first = thread(&mut db, "id:child@domain.test", true);
    assert_eq!(
        (first.summary.count, first.summary.unread, first.summary.new),
        (2, 1, 0)
    );
    assert!(first.rows[0].children && first.rows[0].missing_parent);
    assert_eq!(first.rows[1].depth, 1);
    db.set_conversation_option("work", "id:child@domain.test", OptionKind::Watched, true)
        .unwrap();
    db.set_conversation_option("work", "id:reply@domain.test", OptionKind::Muted, true)
        .unwrap();
    add(&db, "work", "INBOX", 32, "<root@domain.test>", "", true);
    add(
        &db,
        "work",
        "Archive",
        2,
        "<reply@domain.test>",
        "References: <root@domain.test>\r\n",
        false,
    );
    let merged = thread(&mut db, "id:root@domain.test", false);
    assert_eq!(
        merged.rows.iter().map(|r| r.depth).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert_eq!(merged.rows[1].copies.len(), 2);
    assert!(!merged.rows[1].missing_parent);
    assert_eq!(
        (
            merged.summary.count,
            merged.summary.unread,
            merged.summary.new
        ),
        (3, 2, 1)
    );
    assert!(merged.summary.muted && merged.summary.watched);
    db.prepare_conversations("home").unwrap();
    assert_eq!(
        db.conversation("home", "id:reply@domain.test", None, false)
            .unwrap()
            .unwrap()
            .summary
            .count,
        1
    );
    drop(db);
    let mut db = Store::open(&path).unwrap();
    assert_eq!(db.watched_conversations("work").unwrap().len(), 1);
    db.set_conversation_option("work", "id:root@domain.test", OptionKind::Muted, false)
        .unwrap();
    let restored = thread(&mut db, "id:reply@domain.test", true);
    assert!(!restored.summary.muted && restored.summary.watched);
    assert_eq!(
        thread(&mut db, "id:child@domain.test", false).summary.new,
        0
    );
    db.db
        .execute(
            "DELETE FROM imap_folders WHERE account='work' AND folder='Archive'",
            [],
        )
        .unwrap();
    let removed = thread(&mut db, "id:child@domain.test", false);
    assert_eq!(removed.rows[1].copies.len(), 1);
    assert_eq!(removed.summary.unread, 1);
    db.set_conversation_option("work", "id:root@domain.test", OptionKind::Watched, false)
        .unwrap();
    assert!(db.watched_conversations("work").unwrap().is_empty());
}

#[test]
fn cycles_subject_collisions_legacy_headers_and_removal() {
    let temp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&temp.path().join("cache.db")).unwrap();
    add(
        &db,
        "work",
        "INBOX",
        1,
        "<a@d>",
        "References: <b@d>\r\n",
        false,
    );
    add(
        &db,
        "work",
        "INBOX",
        2,
        "<b@d>",
        "References: <a@d> <b@d>\r\n",
        false,
    );
    add(&db, "work", "INBOX", 3, "broken-id", "", false);
    add(&db, "work", "INBOX", 4, "", "", false);
    assert_eq!(thread(&mut db, "id:a@d", false).summary.count, 2);
    for uid in [3, 4] {
        let key = db
            .conversation_node(
                "work",
                &Location {
                    folder: "INBOX".into(),
                    epoch: 12,
                    uid,
                },
            )
            .unwrap();
        assert_eq!(thread(&mut db, &key, false).summary.count, 1);
    }
    // Older caches retained an envelope subset before threading headers were requested.
    let raw=b"From: Lin <lin@d>\r\nSubject: Actual title\r\nMessage-ID: <c@d>\r\nIn-Reply-To: <a@d>\r\n\r\nBody";
    db.db.execute("INSERT INTO imap_messages(account,folder,uid_validity,uid,raw) VALUES('work','INBOX',12,3,?1)",[raw.as_slice()]).unwrap();
    assert_eq!(thread(&mut db, "id:c@d", false).summary.count, 3);
    db.set_conversation_option("work", "id:c@d", OptionKind::Watched, true)
        .unwrap();
    db.evict_bodies("work", "INBOX").unwrap();
    assert_eq!(thread(&mut db, "id:c@d", false).summary.count, 3);
    db.purge_received("work").unwrap();
    db.prepare_conversations("work").unwrap();
    assert!(
        db.conversation("work", "id:c@d", None, false)
            .unwrap()
            .is_none()
    );
    assert!(db.watched_conversations("work").unwrap().is_empty());
}

#[test]
fn chain_can_connect_siblings_through_an_unsynced_ancestor() {
    let temp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&temp.path().join("cache.db")).unwrap();
    add(&db, "work", "INBOX", 1, "<root@d>", "", true);
    add(
        &db,
        "work",
        "INBOX",
        2,
        "<b@d>",
        "References: <root@d>\r\n <absent@d>\r\n",
        false,
    );
    add(
        &db,
        "work",
        "Sent",
        10,
        "<c@d>",
        "In-Reply-To: <absent@d>\r\n",
        true,
    );
    let t = thread(&mut db, "id:c@d", false);
    assert_eq!(t.summary.count, 3);
    assert!(t.rows[1..].iter().all(|r| r.depth == 1 && r.missing_parent));
}

#[test]
fn muted_and_unwatched_topics_do_not_notify_and_restoring_one_only_affects_future_arrivals() {
    let temp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&temp.path().join("cache.db")).unwrap();
    for (uid, id) in [(5, "<a@d>"), (6, "<b@d>")] {
        add(&db, "work", "INBOX", uid, id, "", false);
    }
    db.prepare_conversations("work").unwrap();
    for id in ["id:a@d", "id:b@d"] {
        db.set_conversation_option("work", id, OptionKind::Watched, true)
            .unwrap();
    }
    db.set_conversation_option("work", "id:a@d", OptionKind::Muted, true)
        .unwrap();
    for (uid, key, parent, seen) in [
        (7, "x", "a", false),
        (8, "y", "b", false),
        (9, "z", "b", true),
        (10, "p", "other", false),
    ] {
        add(
            &db,
            "work",
            "INBOX",
            uid,
            &format!("<{key}@d>"),
            &format!("References: <{parent}@d>\r\n"),
            seen,
        );
    }
    assert_eq!(db.conversation_notices("work").unwrap().len(), 1);
    assert_eq!(thread(&mut db, "id:a@d", false).summary.unread, 2);
    assert!(db.conversation_notices("work").unwrap().is_empty());
    db.set_conversation_option("work", "id:a@d", OptionKind::Muted, false)
        .unwrap();
    add(
        &db,
        "work",
        "INBOX",
        3,
        "<old@d>",
        "References: <a@d>\r\n",
        false,
    );
    add(&db, "work", "INBOX", 11, "<a@d>", "", false);
    assert!(db.conversation_notices("work").unwrap().is_empty());
    add(
        &db,
        "work",
        "INBOX",
        12,
        "<future@d>",
        "References: <a@d>\r\n",
        false,
    );
    assert_eq!(db.conversation_notices("work").unwrap().len(), 1);
}
