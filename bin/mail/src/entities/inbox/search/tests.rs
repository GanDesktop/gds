use super::{Scope, Store};
use crate::entities::inbox::RawMessage;

fn mail(uid: u32, title: &str, body: &str) -> RawMessage {
    RawMessage { uid, raw: format!("From: Lin <lin@example.org>\r\nSubject: {title}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}").into_bytes() }
}

#[test]
fn decoded_short_chinese_phrase_across_folders_with_epoch_and_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mail.db");
    let mut store = Store::open(&path).unwrap();
    let scope = Scope {
        account: Some("work".into()),
        folder: None,
    };
    // This message predates creation of the search index.
    store
        .apply_page("work", "INBOX", 2, 1, &[mail(9, "Trip", "请提交报销单")])
        .unwrap();
    assert!(store.index_search(&scope, false, |_| true).unwrap());
    store.apply_page("work", "项目", 2, 1, &[RawMessage { uid: 9, raw: b"Subject: Travel\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n<p>=E6=8A=A5=E9=94=80</p>".to_vec() }]).unwrap();
    store
        .apply_page("home", "INBOX", 2, 1, &[mail(9, "Private", "报销单")])
        .unwrap();
    drop(store);
    let mut offline = Store::open(&path).unwrap();
    assert!(offline.index_search(&scope, false, |_| true).unwrap());
    let found = offline.search(&scope, "报销", 10, 0).unwrap();
    assert_eq!(found.len(), 2);
    assert!(
        found
            .iter()
            .all(|r| r.excerpt.contains("报销") && !r.subject.contains("报销"))
    );
    assert_eq!(offline.search(&scope, "报销单", 10, 0).unwrap().len(), 1);
    assert_eq!(offline.search(&scope, "TRIp", 10, 0).unwrap()[0].uid, 9);
    assert_eq!(
        offline.search(&scope, "lin@example", 10, 0).unwrap().len(),
        1
    );
    let folder = Scope {
        account: Some("work".into()),
        folder: Some("项目".into()),
    };
    assert_eq!(
        offline.search(&folder, "报销", 10, 0).unwrap()[0].subject,
        "Travel"
    );
    assert_eq!(
        offline.search(&scope, "报销", 1, 1).unwrap()[0].folder,
        "项目"
    );
    offline.apply_page("work", "项目", 2, 0, &[]).unwrap();
    offline
        .apply_page("work", "INBOX", 3, 1, &[mail(9, "Replacement", "New body")])
        .unwrap();
    assert!(offline.search(&scope, "报销", 10, 0).unwrap().is_empty());
    assert!(offline.index_search(&scope, false, |_| true).unwrap());
    assert_eq!(
        offline.search(&scope, "new body", 10, 0).unwrap()[0].uid_validity,
        3
    );
    // Same identity, replaced raw content must also invalidate the projection.
    offline
        .apply_page("work", "INBOX", 3, 1, &[mail(9, "Corrected", "修订")])
        .unwrap();
    assert!(offline.index_search(&scope, false, |_| true).unwrap());
    assert!(
        offline
            .search(&scope, "new body", 10, 0)
            .unwrap()
            .is_empty()
    );
    assert_eq!(offline.search(&scope, "修订", 10, 0).unwrap().len(), 1);
    let all = Scope::default();
    assert!(offline.index_search(&all, false, |_| true).unwrap());
    assert_eq!(
        offline.search(&all, "报销", 10, 0).unwrap()[0].account,
        "home"
    );
}

#[test]
fn rebuild_resumes_at_batch_boundary_and_treats_syntax_literally() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("cache")).unwrap();
    let scope = Scope::default();
    let docs = (1..=20)
        .map(|i| mail(i, "Réunion", "liquid \"OR\" 10%_... 驗證"))
        .collect::<Vec<_>>();
    store.apply_page("test", "INBOX", 1, 20, &docs).unwrap();
    assert!(
        !store
            .index_search(&scope, true, |p| p.done == 0 && p.pending == 20)
            .unwrap()
    );
    let partial = store.search(&scope, "液", 5, 0).unwrap();
    assert!(partial.is_empty());
    assert!(store.index_search(&scope, false, |_| true).unwrap());
    assert_eq!(store.search(&scope, "\"OR\"", 21, 0).unwrap().len(), 20);
    assert_eq!(store.search(&scope, "%_", 21, 0).unwrap().len(), 20);
    assert_eq!(store.search(&scope, "RÉ", 21, 0).unwrap().len(), 20);
    assert!(store.index_search(&scope, true, |_| true).unwrap());
    assert_eq!(
        store.search(&scope, "not OR liquid", 21, 0).unwrap().len(),
        0
    );
    assert!(store.search(&scope, " ", 3, 0).is_err());
}

#[test]
fn headers_are_searchable_before_download_and_after_body_eviction() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("cache")).unwrap();
    store.db.execute("INSERT INTO imap_folders(account,folder,uid_validity,server_count) VALUES ('a','INBOX',1,1)", []).unwrap();
    store
        .db
        .execute(
            "INSERT INTO imap_headers VALUES ('a','INBOX',1,2,?1,120,'[]')",
            [b"From: header@example.org\r\nSubject: Unfetched\r\n\r\n".as_slice()],
        )
        .unwrap();
    let scope = Scope::default();
    store.index_search(&scope, false, |_| true).unwrap();
    let hits = store.search(&scope, "Unfetched", 10, 0).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(!hits[0].body_cached);
    assert!(hits[0].excerpt.is_empty());
    store
        .db
        .execute(
            "INSERT INTO imap_messages VALUES ('a','INBOX',1,2,?1)",
            [mail(2, "Unfetched", "报销").raw],
        )
        .unwrap();
    store.index_search(&scope, false, |_| true).unwrap();
    assert!(store.search(&scope, "报销", 10, 0).unwrap()[0].body_cached);
    store
        .db
        .execute("DELETE FROM imap_messages WHERE account='a'", [])
        .unwrap();
    store.index_search(&scope, false, |_| true).unwrap();
    assert!(store.search(&scope, "报销", 10, 0).unwrap().is_empty());
    assert!(!store.search(&scope, "Unfetched", 10, 0).unwrap()[0].body_cached);
    store
        .db
        .execute("DELETE FROM imap_headers WHERE account='a'", [])
        .unwrap();
    assert!(store.search(&scope, "Unfetched", 10, 0).unwrap().is_empty());
}
