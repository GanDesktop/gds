use super::*;
use serde_json::{Value, json};

fn package() -> Value {
    serde_json::from_slice(include_bytes!(
        "../../../examples/extensions/correspondence.json"
    ))
    .unwrap()
}
fn bytes(p: &Value) -> Vec<u8> {
    serde_json::to_vec(p).unwrap()
}
fn row(store: &Store) -> Installed {
    store.list().unwrap().remove(0)
}
fn set(db: &mut Store, permission: Option<Permission>, value: bool) {
    let item = row(db);
    db.change(&item.package.id, item.revision, permission, value)
        .unwrap();
}
fn selected() -> Headers {
    Headers {
        subject: "Case 42".into(),
        from: "Support <owner@example.test>".into(),
        address: Some("owner@example.test".into()),
        id: "<42@example.test>".into(),
    }
}
#[test]
fn revoked_or_updated_preview_cannot_reach_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(dir.path(), "alpha").unwrap();
    let profile = package();
    let package = bytes(&profile);
    db.install(&package).unwrap();
    let h = selected();
    let current = row(&db);
    let id = current.package.id;
    assert!(!current.enabled && !current.read_headers && !current.send_mail);
    set(&mut db, None, true);
    set(&mut db, Some(Permission::ReadHeaders), true);
    let rev = row(&db).revision;
    assert!(matches!(
        db.preview(&id, rev, 0, Some(&h)),
        Ok(Preview::Headers(_))
    ));
    assert!(db.preview(&id, rev, 1, Some(&h)).is_err());
    set(&mut db, Some(Permission::SendMail), true);
    let rev = row(&db).revision;
    let original = db.preview(&id, rev, 1, Some(&h)).unwrap();
    assert!(
        db.confirm(
            &id,
            rev,
            1,
            Some(&h),
            &Preview::Headers(vec![]),
            || -> Result<()> { panic!("unreviewed send") }
        )
        .is_err()
    );
    let mut other = Store::open(dir.path(), "alpha").unwrap();
    set(&mut other, Some(Permission::SendMail), false);
    assert!(
        db.confirm(&id, rev, 1, Some(&h), &original, || -> Result<()> {
            panic!("stale confirmation")
        })
        .is_err()
    );
    assert!(db.preview(&id, row(&db).revision, 1, Some(&h)).is_err());
    set(&mut db, Some(Permission::SendMail), true);
    let rev = row(&db).revision;
    let preview = db.preview(&id, rev, 1, Some(&h)).unwrap();
    let authorized = db
        .confirm(&id, rev, 1, Some(&h), &preview, || Ok(42))
        .unwrap();
    assert_eq!(authorized, 42);
    set(&mut other, Some(Permission::ReadHeaders), false);
    assert!(db.preview(&id, row(&db).revision, 0, Some(&h)).is_err());
    assert!(db.preview(&id, row(&db).revision, 1, Some(&h)).is_err());
    let mut changed = profile;
    changed["version"] = json!("2.0");
    changed["actions"][1]["to"] = json!("fixed@example.test");
    db.install(&bytes(&changed)).unwrap();
    let updated = row(&db);
    assert!(!updated.enabled && !updated.send_mail && !updated.read_headers);
    set(&mut db, None, true);
    set(&mut db, Some(Permission::SendMail), true);
    assert!(matches!(
        db.preview(&id, row(&db).revision, 1, None),
        Ok(Preview::Mail { .. })
    ));
    set(&mut db, None, false);
    assert!(db.preview(&id, row(&db).revision, 1, None).is_err());
    assert!(
        Store::open(dir.path(), "another-account")
            .unwrap()
            .list()
            .unwrap()
            .is_empty()
    );
    changed["api_version"] = json!(42);
    changed["actions"] = json!("a future format");
    db.install(&bytes(&changed)).unwrap();
    assert!(!row(&db).package.compatible());
    assert!(db.change(&id, row(&db).revision, None, true).is_err());
    assert!(db.preview(&id, row(&db).revision, 0, None).is_err());
}
#[test]
fn manifests_cannot_request_files_code_or_arbitrary_message_fields() {
    let mut p = package();
    p["command"] = json!("arbitrary-program");
    assert!(Package::parse(&bytes(&p)).is_err());
    let mut p = package();
    p["actions"][0]["fields"] = json!(["body"]);
    assert!(Package::parse(&bytes(&p)).is_err());
    let mut p = package();
    p["actions"][1]["bcc"] = json!("arbitrary@example.test");
    assert!(Package::parse(&bytes(&p)).is_err());
    let mut p = package();
    p["actions"][1]["to"] = json!("a@example.test, b@example.test");
    assert!(Package::parse(&bytes(&p)).is_err());
    assert!(Package::parse(&vec![b' '; MAX_MANIFEST + 1]).is_err());
}
