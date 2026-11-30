use super::*;
use crate::entities::draft_replica::Head;
use tempfile::tempdir;

fn entry(id: Uuid, revision: u64, body: &str) -> Entry {
    Entry {
        id,
        revision,
        fields: Fields {
            body: body.into(),
            ..Default::default()
        },
    }
}
fn head() -> Head {
    Head {
        folder: "drafts".into(),
        epoch: 430,
        uid: 1,
        version: "v1".into(),
    }
}
fn accepted(id: Uuid, hash: String) -> Update {
    Update {
        id,
        observed: Some(hash),
        kind: Kind::Base,
        head: Some(head()),
        bundle: None,
        variants: Vec::new(),
    }
}
fn deleted(id: Uuid, hash: String) -> Update {
    Update {
        id,
        observed: Some(hash),
        kind: Kind::Gone,
        head: None,
        bundle: None,
        variants: Vec::new(),
    }
}

#[test]
fn migrate_v0_without_rewriting_fields_or_attachment_bytes() {
    let dir = tempdir().unwrap();
    let (db, _) = Store::open(dir.path(), Some("a"), Some("b")).unwrap();
    let id = Uuid::new_v4();
    let mut row = entry(id, 1, "old body");
    row.fields.attachments.push(Attachment::from_bytes(
        "old.bin".into(),
        b"original".as_slice().into(),
    ));
    db.save(&row).unwrap();
    let pristine = field_json(&db.disk.lock().unwrap().db, id).unwrap();
    db.disk
        .lock()
        .unwrap()
        .db
        .execute_batch("DROP TABLE server_drafts; PRAGMA user_version=0;")
        .unwrap();
    drop(db);
    let (db, rows) = Store::open(dir.path(), Some("a"), Some("b")).unwrap();
    assert_eq!(rows[0].id, id);
    assert_eq!(
        field_json(&db.disk.lock().unwrap().db, id).unwrap(),
        pristine
    );
    assert_eq!(
        db.snapshot_bytes(id, &rows[0].fields.attachments[0])
            .unwrap(),
        b"original"
    );
    assert!(!db.has_server_state().unwrap());
}
#[test]
fn pending_and_open_editor_survive_a_remote_deletion_during_network_io() {
    let dir = tempdir().unwrap();
    let (db, _) = Store::open(dir.path(), None, None).unwrap();
    let id = Uuid::new_v4();
    db.save(&entry(id, 1, "baseline")).unwrap();
    let hash = digest(
        &field_json(&db.disk.lock().unwrap().db, id)
            .unwrap()
            .unwrap(),
    );
    db.apply_remote(accepted(id, hash.clone())).unwrap();
    db.server_sync(None, |_| {
        assert!(db.queue(entry(id, 2, "typed while IMAP was running")));
        Ok(Reply {
            folder: Some("drafts".into()),
            errors: Vec::new(),
            updates: vec![deleted(id, hash.clone())],
        })
    })
    .unwrap();
    db.drain().unwrap();
    let (local, conflicts) = db.server_entries().unwrap();
    assert_eq!(local[0].fields.body, "typed while IMAP was running");
    assert!(conflicts[0].variants.is_empty());
    let tag = Store::comparison_tag(id, Some(&local[0].fields), &conflicts[0]).unwrap();
    db.save(&entry(id, 3, "another local edit")).unwrap();
    assert!(
        db.resolve_server(id, Resolution::Server(0), Some(&tag))
            .is_err()
    );
    db.protect_server_editor(Some(id));
    let current = digest(
        &field_json(&db.disk.lock().unwrap().db, id)
            .unwrap()
            .unwrap(),
    );
    db.apply_remote(deleted(id, current)).unwrap();
    assert_eq!(
        db.server_entries().unwrap().0[0].fields.body,
        "another local edit"
    );
}

#[test]
fn protected_draft_retains_policy_on_restart_and_omits_bytes_from_imap_sync() {
    use crate::entities::protection::Protection;
    let dir = tempdir().unwrap();
    let (db, _) = Store::open(dir.path(), Some("a"), Some("b")).unwrap();
    let id = Uuid::new_v4();
    let mut row = entry(id, 1, "prior unprotected draft");
    db.save(&row).unwrap();
    let hash = digest(
        &field_json(&db.disk.lock().unwrap().db, id)
            .unwrap()
            .unwrap(),
    );
    db.apply_remote(accepted(id, hash)).unwrap();
    row.revision = 2;
    row.fields.body = "protected content marker".into();
    row.fields.protection = Protection {
        encrypt: true,
        ..Default::default()
    };
    db.save(&row).unwrap();
    drop(db);
    let (db, rows) = Store::open(dir.path(), Some("a"), Some("b")).unwrap();
    assert!(rows[0].fields.protection.encrypt);
    let request = db.request(None).unwrap();
    assert_eq!(request.private, vec![id]);
    assert!(!request.local.contains_key(&id));
    assert!(
        !serde_json::to_string(&request)
            .unwrap()
            .contains("protected content marker")
    );
}
