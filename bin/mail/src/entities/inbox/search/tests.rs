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
        accounts: Some(vec!["work".into()]),
        folder: None,
        ..Scope::default()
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
        accounts: Some(vec!["work".into()]),
        folder: Some("项目".into()),
        ..Scope::default()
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

#[test]
fn structured_filters_combine_decoded_recipient_utc_window_attachment_and_effective_flags() {
    use super::Criteria;
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("inbox")).unwrap();
    let fixture = |uid: u32, date: &str, disp: &str| {
        RawMessage{uid,raw:format!(
        "From: Finance <billing@example.org>\r\nCc: =?utf-8?B?5Lya6K6h?= <office@example.org>\r\nSubject: Journal\r\nDate: {date}\r\nContent-Type: multipart/mixed; boundary=a\r\n\r\n--a\r\nContent-Type: text/plain\r\n\r\nreport\r\n--a\r\nContent-Type: image/png\r\nContent-Disposition: {disp}; filename=chart.png\r\n\r\nchart\r\n--a--\r\n"
    ).into_bytes()}
    };
    let inside = "Mon, 30 Nov 2026 00:45:00 +0800";
    let after = "Mon, 30 Nov 2026 01:00:00 +0800";
    store
        .apply_page(
            "office",
            "INBOX",
            1,
            4,
            &[
                fixture(1, inside, "attachment"),
                fixture(2, inside, "inline"),
                fixture(3, after, "attachment"),
                fixture(4, inside, "attachment"),
            ],
        )
        .unwrap();
    store
        .db
        .execute(
            "UPDATE imap_headers SET flags=? WHERE uid=4",
            [r#"["\\Seen"]"#],
        )
        .unwrap();
    store
        .apply_page("paused", "INBOX", 1, 1, &[fixture(1, inside, "attachment")])
        .unwrap();
    store
        .index_search(&Scope::default(), false, |_| true)
        .unwrap();
    let scope = Scope {
        accounts: Some(vec!["office".into()]),
        folder: None,
        list: false,
        filters: Criteria {
            sender: "FINANCE".into(),
            recipient: "会计".into(),
            subject: "jour".into(),
            since: "2026-11-29T16:30:00Z".into(),
            before: "2026-11-29T12:00:00-05:00".into(),
            unread: true,
            attachments: true,
        }
        .filters()
        .unwrap(),
    };
    let rows = store.search(&scope, "", 20, 0).unwrap();
    assert_eq!(rows.iter().map(|r| r.uid).collect::<Vec<_>>(), vec![1]);
    assert_eq!(rows[0].has_attachment, Some(true));
    assert_eq!(store.inbox_unread(&["office".into()]).unwrap(), 3);
    assert!(
        store
            .search(
                &Scope {
                    accounts: Some(vec![]),
                    ..scope
                },
                "",
                20,
                0
            )
            .unwrap()
            .is_empty()
    );
}

#[test]
fn upgrading_a_populated_search_index_backfills_properties_without_redownloading() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("mail.sqlite3")).unwrap();
    store
        .apply_page(
            "old",
            "INBOX",
            9,
            1,
            &[mail(1, "Receipt", "Saved before upgrade")],
        )
        .unwrap();
    store
        .db
        .execute_batch(include_str!("../search.sql"))
        .unwrap();
    store.db.execute_batch("INSERT INTO mail_search_text(rowid,sender,subject,body) SELECT id,'Lin','Receipt','Old projection' FROM mail_search_keys;
        UPDATE mail_search_keys SET indexed=1;").unwrap();
    store
        .index_search(&Scope::default(), false, |_| true)
        .unwrap();
    let rows = store
        .search(&Scope::default(), "before upgrade", 10, 0)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].has_attachment, Some(false));
}

#[test]
fn cache_coverage_counts_only_the_selected_accounts_and_folders() -> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let mut store = Store::open(&data.path().join("mail.sqlite3"))?;
    store.apply_page(
        "work",
        "INBOX",
        1,
        4,
        &[mail(3, "Budget", "draft"), mail(4, "Done", "receipt")],
    )?;
    store.apply_page("other", "INBOX", 1, 32, &[mail(1, "Other", "result")])?;
    store.db.execute(
        "DELETE FROM imap_messages WHERE account='work' AND uid=3",
        [],
    )?;
    store.db.execute(
        "INSERT INTO imap_mailboxes(account,folder,selectable,flags) VALUES ('work','Sent',1,'[]')",
        [],
    )?;
    let mut scope = Scope {
        accounts: Some(vec!["work".into()]),
        ..Default::default()
    };
    let summary = store.search_coverage(&scope)?;
    assert_eq!(
        (
            summary.headers_only,
            summary.missing_headers,
            summary.unvisited_folders
        ),
        (1, 2, 1)
    );
    scope.folder = Some("INBOX".into());
    assert_eq!(store.search_coverage(&scope)?.unvisited_folders, 0);
    scope.accounts = Some(vec![]);
    assert_eq!(store.search_coverage(&scope)?, super::Coverage::default());
    Ok(())
}

#[test]
fn server_matches_merge_by_account_folder_generation_uid_before_pagination() {
    use super::ServerKeys;
    use crate::entities::inbox::SearchBatch;
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("mail")).unwrap();
    for (account, folder) in [
        ("work", "INBOX"),
        ("personal", "INBOX"),
        ("work", "Archive"),
    ] {
        store
            .apply_page(account, folder, 4, 1, &[mail(9, "Summary", "unrelated")])
            .unwrap();
    }
    store
        .apply_page(
            "work",
            "INBOX",
            4,
            2,
            &[
                mail(9, "Summary", "irrelevant"),
                mail(10, "Cached needle", "cached body"),
            ],
        )
        .unwrap();
    let scope = Scope::default();
    let keys = |account: &str, folder: &str, epoch, uids: Vec<u32>| ServerKeys {
        account: account.into(),
        folder: folder.into(),
        epoch,
        uids,
    };
    let live = vec![
        keys("personal", "INBOX", 3, vec![9]),
        keys("work", "Archive", 4, vec![9]),
        keys("work", "INBOX", 4, vec![10, 10]),
    ];
    store.index_search(&scope, false, |_| true).unwrap();
    let results = store
        .search_with_server(&scope, "needle", 10, 0, &live)
        .unwrap();
    assert_eq!(results.len(), 2);
    assert!(
        results
            .iter()
            .all(|r| r.server_match && r.account == "work")
    );
    assert_eq!(
        store
            .search_with_server(&scope, "needle", 1, 1, &live)
            .unwrap()[0]
            .uid,
        10
    );
    let only_remote = vec![keys("work", "Archive", 4, vec![9])];
    let both = store
        .search_with_server(&scope, "needle", 10, 0, &only_remote)
        .unwrap();
    assert_eq!(both.iter().filter(|r| r.server_match).count(), 1);
    assert_eq!(both.iter().filter(|r| !r.server_match).count(), 1);
    assert_eq!(store.search(&scope, "needle", 10, 0).unwrap().len(), 1);

    let batch: SearchBatch = serde_json::from_value(serde_json::json!({
    "epoch":5,"count":5,"matched":1,"truncated":0,"headers":[
       {"uid":1,"header":"U3ViamVjdDogMQ0KDQo=","size":25,"flags":[]}
    ]}))
    .unwrap();
    store.save_search_batch("work", "Archive", batch).unwrap();
    store.index_search(&scope, false, |_| true).unwrap();
    assert_eq!(
        store
            .search_with_server(&scope, "needle", 10, 0, &only_remote)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn sparse_server_hit_does_not_skip_ordinary_history_after_rename() -> anyhow::Result<()> {
    use crate::entities::inbox::{
        SearchBatch, Update,
        actions::Renamed,
        listing::{Order, Position},
    };
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("mail"))?;
    let search: SearchBatch = serde_json::from_value(
        serde_json::json!({"epoch":5,"count":40,"matched":1,"truncated":0,
        "headers":[{"uid":1,"header":"U3ViamVjdDogMQ0KDQo=","size":30,"flags":[]}]}),
    )?;
    store.save_search_batch("work", "Old", search)?;
    let header =
        |uid| serde_json::json!({"uid":uid,"header":"U3ViamVjdDogMg0KDQo=","size":30,"flags":[]});
    let window = |uid| -> anyhow::Result<Update> {
        Ok(serde_json::from_value(
            serde_json::json!({"epoch":5,"count":40,"older":true,
        "page_uids":[uid],"checkpoint":null,"catch_up":null,"flags":{},"deleted":[],"headers":[header(uid)],"bodies":[]}),
        )?)
    };
    store.apply_update("work", "Old", &window(21)?)?;
    let before = |store: &mut Store, folder: &str| -> anyhow::Result<Option<u32>> {
        Ok(store
            .ordered_page("work", folder, Order::default(), Position::default(), 5)?
            .unwrap()
            .1
            .remote_before)
    };
    assert_eq!(before(&mut store, "Old")?, Some(21));
    store.record_renames(
        "work",
        &[Renamed {
            old: "Old".into(),
            new: "New".into(),
            epoch: 5,
        }],
    )?;
    assert_eq!(before(&mut store, "New")?, Some(21));
    store.apply_update("work", "New", &window(1)?)?;
    assert_eq!(
        store
            .db
            .query_row("SELECT count(*) FROM imap_search_sparse", [], |row| row
                .get::<_, i64>(0))?,
        0
    );
    Ok(())
}
