use super::{RawMessage, Snapshot, Store};
use std::sync::Barrier;

fn message(uid: u32, raw: &[u8]) -> RawMessage {
    RawMessage {
        uid,
        raw: raw.to_vec(),
    }
}

#[test]
fn unversioned_cache_upgrades_once_and_can_reopen_during_a_write() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mail.sqlite");
    let mut legacy = rusqlite::Connection::open(&path).unwrap();
    legacy.execute_batch(include_str!("schema.sql")).unwrap();
    legacy
        .execute(
            "INSERT INTO imap_folders VALUES ('account', 'INBOX', 42, 1)",
            [],
        )
        .unwrap();
    legacy
        .execute(
            "INSERT INTO imap_messages VALUES ('account', 'INBOX', 42, 1, ?1)",
            [b"legacy mail".as_slice()],
        )
        .unwrap();
    let upgraded = Store::open(&path).unwrap();
    assert_eq!(
        super::schema_version(&legacy).unwrap(),
        super::SCHEMA_VERSION
    );
    drop(upgraded);

    let writer = legacy
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let reader = Store::open(&path).unwrap();
    assert_eq!(
        reader
            .read("account", "INBOX", None, 2)
            .unwrap()
            .unwrap()
            .messages,
        [message(1, b"legacy mail")]
    );
    writer.rollback().unwrap();
}

#[test]
fn unsupported_database_version_reports_an_error_and_leaves_the_file_untouched() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mail.sqlite");
    let future = rusqlite::Connection::open(&path).unwrap();
    future
        .execute_batch(
            "CREATE TABLE future_mail (body TEXT);
                          INSERT INTO future_mail VALUES ('preserve this');
                          PRAGMA user_version = 99;",
        )
        .unwrap();
    drop(future);
    let before = std::fs::read(&path).unwrap();
    let error = Store::open(&path).err().unwrap().to_string();
    assert!(
        error.contains("Unsupported mailbox database version 99"),
        "{error}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn fresh_and_empty_mailboxes_remain_distinct_after_reopening() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mail.sqlite");
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.read("account", "INBOX", None, 10).unwrap(), None);
    store.apply_page("account", "inbox", 42, 0, &[]).unwrap();
    drop(store);
    let offline = Store::open(&path).unwrap();
    assert_eq!(
        offline.read("account", "INBOX", None, 10).unwrap(),
        Some(Snapshot {
            uid_validity: 42,
            mailbox_count: 0,
            messages: vec![],
        })
    );
}

#[test]
fn repeated_and_skipped_pages_keep_older_messages_without_duplicate_uids() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mail.sqlite");
    let mut store = Store::open(&path).unwrap();
    let older = [
        message(3, b"Subject: Older\r\n\r\n\xff\x00"),
        message(7, b"seven"),
    ];
    let latest = [message(7, b"seven"), message(u32::MAX, b"newest")];
    store.apply_page("home", "INBOX", 4, 20, &older).unwrap();
    store.apply_page("home", "INBOX", 4, 21, &latest).unwrap();
    store.apply_page("home", "INBOX", 4, 21, &latest).unwrap();
    store.apply_page("home", "INBOX", 4, 22, &[]).unwrap();
    drop(store);

    let offline = Store::open(&path).unwrap();
    let first = offline.read("home", "INBOX", None, 2).unwrap().unwrap();
    assert_eq!(first.mailbox_count, 22);
    assert_eq!(
        first.messages,
        [message(u32::MAX, b"newest"), message(7, b"seven")]
    );
    let next = offline.read("home", "INBOX", Some(7), 2).unwrap().unwrap();
    assert_eq!(
        next.messages,
        [message(3, b"Subject: Older\r\n\r\n\xff\x00")]
    );
}

#[test]
fn epoch_replacement_and_empty_sync_only_clear_their_own_mailbox() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mail.sqlite");
    let mut store = Store::open(&path).unwrap();
    store
        .apply_page("work", "INBOX", 900, 2, &[message(2, b"old")])
        .unwrap();
    store
        .apply_page("work", "Archive", 900, 1, &[message(2, b"archived")])
        .unwrap();
    store
        .apply_page("home", "INBOX", 900, 1, &[message(2, b"personal")])
        .unwrap();

    store
        .apply_page("work", "INBOX", 5, 1, &[message(2, b"new epoch")])
        .unwrap();
    assert_eq!(
        store.read("work", "INBOX", None, 10).unwrap(),
        Some(Snapshot {
            uid_validity: 5,
            mailbox_count: 1,
            messages: vec![message(2, b"new epoch")],
        })
    );
    store.apply_page("work", "INBOX", 5, 0, &[]).unwrap();
    assert!(
        store
            .read("work", "INBOX", None, 10)
            .unwrap()
            .unwrap()
            .messages
            .is_empty()
    );
    assert_eq!(
        store
            .read("work", "Archive", None, 10)
            .unwrap()
            .unwrap()
            .messages,
        [message(2, b"archived")]
    );
    assert_eq!(
        store
            .read("home", "INBOX", None, 10)
            .unwrap()
            .unwrap()
            .messages,
        [message(2, b"personal")]
    );
}

#[test]
fn invalid_page_rolls_back_epoch_deletion_count_and_earlier_inserts() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mail.sqlite");
    let mut store = Store::open(&path).unwrap();
    store
        .apply_page("work", "INBOX", 9, 1, &[message(1, b"last good")])
        .unwrap();
    assert!(
        store
            .apply_page(
                "work",
                "INBOX",
                10,
                2,
                &[message(1, b"new"), message(0, b"bad")]
            )
            .is_err()
    );
    assert_eq!(
        Store::open(&path)
            .unwrap()
            .read("work", "INBOX", None, 10)
            .unwrap(),
        Some(Snapshot {
            uid_validity: 9,
            mailbox_count: 1,
            messages: vec![message(1, b"last good")],
        })
    );
}

#[test]
fn concurrent_overlapping_pages_from_two_connections_merge_in_one_epoch() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mail.sqlite");
    let mut first = Store::open(&path).unwrap();
    let mut second = Store::open(&path).unwrap();
    let start = Barrier::new(2);
    std::thread::scope(|threads| {
        threads.spawn(|| {
            start.wait();
            first
                .apply_page("home", "INBOX", 7, 3, &[message(2, b"b"), message(1, b"a")])
                .unwrap();
        });
        start.wait();
        second
            .apply_page("home", "INBOX", 7, 3, &[message(3, b"c"), message(2, b"b")])
            .unwrap();
    });
    assert_eq!(
        first
            .read("home", "INBOX", None, 10)
            .unwrap()
            .unwrap()
            .messages,
        [message(3, b"c"), message(2, b"b"), message(1, b"a")]
    );
}

#[test]
fn header_only_search_hit_opens_its_page_and_stale_folder_ids_fail() {
    use super::Update;
    let path = tempfile::tempdir().unwrap();
    let mut store = Store::open(&path.path().join("archive.sqlite")).unwrap();
    let headers = [15, 14, 1].map(|uid| {
        serde_json::json!({
            "uid":uid,"header":"U3ViamVjdDogQQ0KDQo=","size":47,"flags":[]
        })
    });
    let change: Update = serde_json::from_value(serde_json::json!({
        "epoch":18, "count":3, "older":false,"page_uids":[15,14,1], "flags":{},"deleted":[],
        "headers":headers, "bodies":[]
    }))
    .unwrap();
    store.apply_update("home", "Archive", &change).unwrap();
    assert_eq!(
        store
            .containing_history("home", "Archive", 18, 1, 2)
            .unwrap(),
        vec![None, Some(14)]
    );
    let page = store
        .cached_page("home", "Archive", Some(14), 2)
        .unwrap()
        .unwrap();
    assert_eq!(page.items[0].uid, 1);
    assert!(!page.items[0].complete);
    assert!(
        store
            .containing_history("home", "Archive", 100, 1, 2)
            .is_err()
    );
    let delta: Update = serde_json::from_value(serde_json::json!({
        "epoch":18,"count":2,"older":false,"page_uids":[15,14],"flags":{"15":["\\Seen"]},
        "deleted":[1],"headers":[],"bodies":[]
    }))
    .unwrap();
    store.apply_update("home", "Archive", &delta).unwrap();
    assert!(
        store
            .containing_history("home", "Archive", 18, 1, 2)
            .is_err()
    );
    assert!(
        store
            .save_body("home", "Archive", 18, 1, b"a stale download")
            .is_err()
    );
    assert_eq!(store.known("home", "Archive").unwrap().known, [14, 15]);
}

#[test]
fn evicting_old_mime_keeps_searchable_headers_and_other_folders() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("legacy")).unwrap();
    let mime = b"From: Lin <lin@localhost>\r\nSubject: retained title\r\nDate: Fri, 4 Dec 2026 10:00:00 +0000\r\nContent-Type: text/plain\r\n\r\nonly the original body holds this phrase";
    for (account, folder) in [("home", "INBOX"), ("home", "Archive"), ("work", "Archive")] {
        store
            .apply_page(account, folder, 42, 1, &[message(1, mime)])
            .unwrap();
    }
    assert_eq!(store.evict_bodies("home", "Archive").unwrap(), 1);
    assert_eq!(store.evict_bodies("home", "Archive").unwrap(), 0);
    let page = store
        .cached_page("home", "Archive", None, 20)
        .unwrap()
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(!page.items[0].complete);
    let header = std::str::from_utf8(&page.items[0].raw).unwrap();
    assert!(header.contains("Subject: retained title") && header.contains("From: Lin"));
    assert!(!header.contains("original body") && !header.contains("Content-Type"));
    for (account, folder) in [("home", "INBOX"), ("work", "Archive")] {
        assert_eq!(
            store.raw_body(account, folder, 42, 1).unwrap().unwrap(),
            mime
        );
    }
}
