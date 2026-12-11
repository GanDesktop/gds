use super::*;
use crate::entities::accounts::{Profile, Settings};
use std::sync::{Arc, Barrier};
use tempfile::tempdir;

fn account(graph: bool, id: Uuid, mailbox: &str, send: bool) -> Result<Account> {
    let mut settings = serde_json::json!({"name":"Fixture", "from":"owner@example.test"});
    if graph {
        settings["oauth"] = serde_json::json!({"provider":"microsoft-graph","client_id":"test",
            "tenant":"4fe58e77-c04d-4ddd-a416-c97c573bfe15","send":send,"mailbox":mailbox});
    } else {
        settings["ews"] = serde_json::json!({"user":"owner", "url":"https://example.test/EWS",
            "mailbox":mailbox,"send":send});
    }
    let mut settings: Settings = serde_json::from_value(settings)?;
    if let Some(registration) = settings.oauth.clone() {
        registration.mailbox(&mut settings)?;
    }
    settings.normalize()?;
    Ok(Account::Saved(Arc::new(Profile {
        id,
        revision: 1,
        enabled: true,
        credential: Uuid::nil(),
        settings,
    })))
}

fn row(body: &str) -> Entry {
    Entry {
        id: Uuid::new_v4(),
        revision: 1,
        fields: Fields {
            body: body.into(),
            ..Default::default()
        },
    }
}

#[test]
fn both_permissions_share_history_snapshots_links_and_edit_versions() -> Result<()> {
    for graph in [false, true] {
        let dir = tempdir()?;
        let root = dir.path();
        let profile = Uuid::new_v4();
        let mailbox = "shared@example.test";
        let off = account(graph, profile, mailbox, false)?;
        let on = account(graph, profile, mailbox, true)?;
        let incoming = off.incoming_key()?;
        let sender = off.sender_key()?;
        let (old, _) = Store::open(root, Some(&incoming), None)?;
        let mut a = row("before Send permission");
        a.fields.thread.in_reply_to = Some("<original@example.test>".into());
        a.fields.clouds.push(crate::entities::cloud::Reference {
            id: Uuid::new_v4(),
            name: "Linked".into(),
            size: 4,
        });
        a.fields.attachments.push(Attachment::from_bytes(
            "photo".into(),
            b"private bytes".as_slice().into(),
        ));
        old.save(&a)?;
        a.revision = 2;
        a.fields.body.push('!');
        old.save(&a)?;
        let source = Store::source(a.id, &a.fields)?;
        let conflict = serde_json::json!({"id":a.id, "variants":[]}).to_string();
        old.disk.lock().unwrap().db.execute(
            "INSERT INTO server_drafts(id,conflict) VALUES(?,?)",
            params![a.id.to_string(), conflict],
        )?;
        let (enabled, _) = Store::open(root, Some(&incoming), Some(&sender))?;
        let b = row("created with Send permission");
        enabled.save(&b)?;
        drop(enabled);
        drop(old);

        // Exercise simultaneous first opens from both sides of the permission change.
        let barrier = Barrier::new(2);
        let open = |a: &Account| -> Result<_> {
            barrier.wait();
            Ok(Store::for_account(root, a)?.1.len())
        };
        std::thread::scope(|threads| -> Result<()> {
            let first = threads.spawn(|| open(&on));
            assert_eq!(open(&off)?, 2);
            assert_eq!(first.join().unwrap()?, 2);
            Ok(())
        })?;
        let (store, entries) = Store::for_account(root, &off)?;
        let restored = entries.iter().find(|e| e.id == a.id).unwrap();
        assert_eq!(Store::source(a.id, &restored.fields)?, source);
        assert_eq!(
            store.snapshot_bytes(a.id, &restored.fields.attachments[0])?,
            b"private bytes"
        );
        assert_eq!(store.server_entries()?.1[0].id, a.id);
        assert_eq!(store.disk.lock().unwrap().versions[&a.id].1, 2);

        assert!(
            Store::for_account(root, &account(graph, Uuid::new_v4(), mailbox, true)?)?
                .1
                .is_empty()
        );
        assert!(
            Store::for_account(
                root,
                &account(graph, profile, "different@example.test", false)?
            )?
            .1
            .is_empty()
        );
        // Sending or deleting a recovered draft must not re-import it after restart.
        assert!(store.acknowledge_source(&source)?);
        let mut discard = entries.into_iter().find(|e| e.id == b.id).unwrap();
        discard.fields = Fields::default();
        discard.revision += 1;
        store.save(&discard)?;
        drop(store);
        assert!(Store::for_account(root, &on)?.1.is_empty());
        assert!(Store::for_account(root, &off)?.1.is_empty());
    }
    Ok(())
}

#[test]
fn attachment_conflict_rolls_back_both_databases_and_exact_copies_coalesce() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let account = account(false, Uuid::new_v4(), "target@example.test", false)?;
    let incoming = account.incoming_key()?;
    let sender = account.sender_key()?;
    let (old, _) = Store::open(root, Some(&incoming), None)?;
    let (current, _) = Store::open(root, Some(&incoming), Some(&sender))?;
    let original = row("only old");
    old.save(&original)?;
    let mut same = row("same fields and attachment ID");
    same.fields.attachments.push(Attachment::from_bytes(
        "doc".into(),
        b"aaa".as_slice().into(),
    ));
    current.save(&same)?;
    same.fields.attachments[0].bytes = Some(b"bbb".as_slice().into());
    old.save(&same)?;
    let error = Store::for_account(root, &account)
        .err()
        .unwrap()
        .to_string();
    for path in [
        Store::path(root, Some(&incoming), None)?,
        Store::path(root, Some(&incoming), Some(&sender))?,
    ] {
        assert!(error.contains(path.to_str().unwrap()));
    }
    assert_eq!(Store::open(root, Some(&incoming), None)?.1.len(), 2);
    assert_eq!(
        Store::open(root, Some(&incoming), Some(&sender))?.1.len(),
        1
    );
    let mut from_disk = same.fields.attachments[0].clone();
    from_disk.bytes = None;
    assert_eq!(old.snapshot_bytes(same.id, &from_disk)?, b"bbb");
    assert_eq!(current.snapshot_bytes(same.id, &from_disk)?, b"aaa");
    // Once the conflict has been resolved, an interrupted delete must still roll back the copies.
    old.disk
        .lock()
        .unwrap()
        .db
        .execute("UPDATE snapshots SET bytes=?", [b"aaa".as_slice()])?;
    old.disk.lock().unwrap().db.execute_batch("CREATE TRIGGER fail_migration BEFORE DELETE ON drafts BEGIN SELECT RAISE(ABORT,'interrupted'); END")?;
    assert!(Store::for_account(root, &account).is_err());
    assert_eq!(Store::open(root, Some(&incoming), None)?.1.len(), 2);
    assert_eq!(
        Store::open(root, Some(&incoming), Some(&sender))?.1.len(),
        1
    );
    old.disk
        .lock()
        .unwrap()
        .db
        .execute_batch("DROP TRIGGER fail_migration")?;
    let (merged, entries) = Store::for_account(root, &account)?;
    assert_eq!(entries.len(), 2);
    assert_eq!(merged.snapshot_bytes(same.id, &from_disk)?, b"aaa");
    assert_eq!(Store::for_account(root, &account)?.1.len(), 2);
    Ok(())
}
