use super::*;
use crate::entities::attachment::Attachment;
use tempfile::tempdir;

fn entry(id: Uuid, revision: u64, body: &str) -> Entry {
    Entry {
        id,
        revision,
        fields: Fields {
            to: "reader@example.test".into(),
            cc: "copy@example.test".into(),
            bcc: "blind@example.test".into(),
            subject: "Field notes".into(),
            body: body.into(),
            ..Default::default()
        },
    }
}
fn open(dir: &Path) -> (Store, Vec<Entry>) {
    Store::open(dir, Some("IMAP"), Some("SMTP")).unwrap()
}

#[test]
fn session_checkpoint_waits_for_an_inflight_writer_and_retries_failed_edits() {
    use std::sync::{Arc, mpsc};
    let dir = tempdir().unwrap();
    let store = Arc::new(open(dir.path()).0);
    let checks = checkpoints::Checkpoints::default();
    checks.register(&store);
    let first = Uuid::new_v4();
    let disk = store.disk.lock().unwrap();
    assert!(store.queue(entry(first, 1, "before window close")));
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| store.drain().unwrap());
        // At this point the writer has taken a batch and still owns its pending write.
        while !store.pending.lock().unwrap().latest.is_empty() {
            std::thread::yield_now();
        }
        let (tx, rx) = mpsc::channel();
        let flush = &checks;
        scope.spawn(move || {
            flush.flush().unwrap();
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(30)).is_err());
        drop(disk);
        writer.join().unwrap();
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
    });
    assert_eq!(open(dir.path()).1[0].fields.body, "before window close");
    store.disk.lock().unwrap().db.execute_batch("CREATE TRIGGER simulate_disk_error BEFORE INSERT ON drafts BEGIN SELECT RAISE(ABORT,'cannot save'); END").unwrap();
    let next = Uuid::new_v4();
    assert!(store.queue(entry(next, 1, "retry me")));
    assert!(checks.flush().is_err());
    store
        .disk
        .lock()
        .unwrap()
        .db
        .execute_batch("DROP TRIGGER simulate_disk_error")
        .unwrap();
    checks.flush().unwrap();
    assert!(
        open(dir.path())
            .1
            .iter()
            .any(|row| row.id == next && row.fields.body == "retry me")
    );
}

#[test]
fn two_drafts_reopen_with_stable_ids_and_account_scoped_fields() {
    let dir = tempdir().unwrap();
    let (store, _) = open(dir.path());
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    assert!(store.queue(entry(a, 1, "原稿 A")));
    assert!(!store.queue(entry(b, 2, "原稿 B")));
    store.drain().unwrap();
    let rows = open(dir.path()).1;
    assert_eq!(rows.len(), 2);
    let first = &rows.iter().find(|e| e.id == a).unwrap().fields;
    assert_eq!(
        (
            &*first.body,
            &*first.to,
            &*first.cc,
            &*first.bcc,
            &*first.subject
        ),
        (
            "原稿 A",
            "reader@example.test",
            "copy@example.test",
            "blind@example.test",
            "Field notes"
        )
    );
    assert_eq!(
        rows.iter().find(|e| e.id == b).unwrap().fields.body,
        "原稿 B"
    );
    assert!(
        Store::open(dir.path(), Some("different"), Some("SMTP"))
            .unwrap()
            .1
            .is_empty()
    );
    assert!(
        Store::open(dir.path(), Some("IMAP"), Some("different"))
            .unwrap()
            .1
            .is_empty()
    );
    assert!(Store::open(dir.path(), None, None).unwrap().1.is_empty());
}
#[test]
fn legacy_draft_migrates_once_even_if_interrupted_after_commit() {
    let dir = tempdir().unwrap();
    let key = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(Some("IMAP"), Some("SMTP"))).unwrap())
    );
    let file = File::new(dir.path().join("drafts").join(format!("{key}.json")));
    let old = br#"{"to":"legacy@example.test","subject":"legacy","body":"message"}"#;
    file.write(None, old).unwrap();
    let first = open(dir.path()).1;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].fields.subject, "legacy");
    assert_eq!(file.read().unwrap().unwrap(), b"null");
    file.write(Some(b"null"), old).unwrap();
    let again = open(dir.path()).1;
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].id, first[0].id);
}
#[test]
fn sending_one_draft_retains_other_and_respects_newer_queued_edits() {
    let dir = tempdir().unwrap();
    let (store, _) = open(dir.path());
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    store.save(&entry(a, 1, "submitted")).unwrap();
    store.save(&entry(b, 2, "other")).unwrap();
    store.queue(entry(a, 3, "edits during send"));
    store.sent(a, 1).unwrap();
    store.drain().unwrap();
    assert_eq!(
        open(dir.path())
            .1
            .iter()
            .find(|e| e.id == a)
            .unwrap()
            .fields
            .body,
        "edits during send"
    );
    store.sent(a, 3).unwrap();
    store.save(&entry(a, 3, "stale")).unwrap();
    let rows = open(dir.path()).1;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, b);
}
#[test]
fn competing_windows_conflict_only_on_the_same_draft() {
    let dir = tempdir().unwrap();
    let (original, _) = open(dir.path());
    let id = Uuid::new_v4();
    original.save(&entry(id, 1, "original")).unwrap();
    let (second, _) = open(dir.path());
    original.save(&entry(id, 2, "newer")).unwrap();
    assert!(second.save(&entry(id, 1, "concurrent")).is_err());
    assert!(second.sent(id, 0).is_err());
    second
        .save(&entry(Uuid::new_v4(), 1, "independent"))
        .unwrap();
    assert_eq!(open(dir.path()).1.len(), 2);
}
#[test]
fn immutable_attachments_survive_source_edits_deletion_and_draft_restart() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("资料.txt");
    fs::write(&data, b"original bytes").unwrap();
    let mut a = entry(Uuid::new_v4(), 1, "attached");
    let snapshot = Attachment::snapshot(&data, |_, _| {}).unwrap();
    let second =
        Attachment::from_bytes(snapshot.name.clone(), std::sync::Arc::from(&b"second"[..]));
    a.fields.attachments = vec![snapshot, second];
    let (store, _) = open(dir.path());
    store.save(&a).unwrap();
    fs::write(&data, b"changed").unwrap();
    fs::remove_file(data).unwrap();
    drop(store);
    let (store, entries) = open(dir.path());
    let mut saved = entries[0].clone();
    assert!(saved.fields.attachments.iter().all(|a| a.bytes.is_none()));
    let payload = store.attachments(&saved).unwrap();
    assert_eq!(
        STANDARD.decode(&payload[0].content).unwrap(),
        b"original bytes"
    );
    assert_eq!(STANDARD.decode(&payload[1].content).unwrap(), b"second");
    saved.revision = 1;
    saved.fields.attachments.remove(0);
    store.save(&saved).unwrap();
    let disk = store.disk.lock().unwrap();
    assert_eq!(
        disk.db
            .query_row("SELECT count(*) FROM snapshots", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    drop(disk);
    store.sent(saved.id, 1).unwrap();
    assert_eq!(
        store
            .disk
            .lock()
            .unwrap()
            .db
            .query_row("SELECT count(*) FROM snapshots", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn first_edit_after_smtp_ack_keeps_a_recovered_attachment() {
    let dir = tempdir().unwrap();
    let id = Uuid::new_v4();
    let (store, _) = open(dir.path());
    let mut original = entry(id, 1, "submitted");
    original.fields.attachments.push(Attachment::from_bytes(
        "a.bin".into(),
        std::sync::Arc::from(&b"data"[..]),
    ));
    store.save(&original).unwrap();
    drop(store);
    let (store, mut entries) = open(dir.path());
    let mut editing = entries.pop().unwrap();
    store.sent(id, 0).unwrap();
    editing.revision = 1;
    editing.fields.body = "changed while UI received acknowledgement".into();
    store.save(&editing).unwrap();
    assert_eq!(
        STANDARD
            .decode(&store.attachments(&editing).unwrap()[0].content)
            .unwrap(),
        b"data"
    );
}

#[test]
fn attachment_rejects_non_regular_files_and_reports_actual_progress() {
    let dir = tempdir().unwrap();
    assert!(Attachment::snapshot(dir.path(), |_, _| {}).is_err());
    let path = dir.path().join("file.bin");
    fs::write(&path, vec![5; 210_000]).unwrap();
    let mut last = 0;
    let attachment = Attachment::snapshot(&path, |done, total| {
        assert!(done > last && total == 210_000);
        last = done;
    })
    .unwrap();
    assert_eq!(last, attachment.size);
}

#[test]
fn legacy_queue_source_and_saved_sender_identity_survive_reopen() {
    let old = r#"{"to":"a@example.test","cc":"","bcc":"","subject":"historical","body":"text","attachments":[],"thread":{"in_reply_to":null,"references":[]}}"#;
    let mut fields: Fields = serde_json::from_str(old).unwrap();
    assert!(fields.identity.is_none());
    assert_eq!(serde_json::to_string(&fields).unwrap(), old);
    let id = Uuid::new_v4();
    assert_eq!(
        Store::source(id, &fields).unwrap(),
        format!("{id}:{:x}", Sha256::digest(old.as_bytes()))
    );
    fields.identity = Some(crate::entities::identity::Identity {
        id: Uuid::new_v4(),
        revision: 3,
        from: "Editor <alias@localhost>".into(),
        reply_to: "reply@localhost".into(),
        envelope: "bounce@localhost".into(),
        signature: "Alias signature".into(),
    });
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = Store::open(dir.path(), Some("account"), None).unwrap();
    store
        .save(&Entry {
            id,
            revision: 1,
            fields: fields.clone(),
        })
        .unwrap();
    drop(store);
    let (_, entries) = Store::open(dir.path(), Some("account"), None).unwrap();
    assert_eq!(entries[0].fields.identity, fields.identity);
}

#[test]
#[ignore = "requires a dedicated disposable Linux tmpfs of at most 8 MiB"]
fn a_full_filesystem_preserves_confirmed_draft_and_queued_attachment() -> Result<()> {
    use crate::entities::{inbox, outbox};
    use std::io::Write;
    let location =
        std::env::var_os("GDS_MAIL_TEST_TMPFS").context("mount a private small tmpfs")?;
    let root = Path::new(&location);
    let stat = nix::sys::statfs::statfs(root)?;
    ensure!(
        stat.filesystem_type() == nix::sys::statfs::TMPFS_MAGIC
            && stat.blocks().saturating_mul(stat.block_size() as u64) <= 8 * 1024 * 1024,
        "requires a private temporary filesystem no larger than 8 MiB"
    );
    let temp = tempfile::tempdir_in(root)?;
    let root = temp.path();
    let (drafts, _) = Store::open(root, Some("IMAP"), Some("SMTP"))?;
    let mut original = entry(Uuid::new_v4(), 1, "confirmed");
    original.fields.attachments.push(Attachment::from_bytes(
        "draft.txt".into(),
        std::sync::Arc::from(&b"draft payload"[..]),
    ));
    drafts.save(&original)?;
    let mut inbox = inbox::Store::open(&root.join("inbox.sqlite3"))?;
    let message = b"Subject: Retained\r\n\r\nsearchable original\r\n";
    inbox.apply_page(
        "a",
        "INBOX",
        1,
        1,
        &[inbox::RawMessage {
            uid: 1,
            raw: message.to_vec(),
        }],
    )?;
    inbox.repair_search_storage()?;
    let mime=b"Content-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=queued.bin\r\n\r\nqueued attachment\xff";
    let mut queue = outbox::Store::open(root, "SMTP")?;
    let id = queue.enqueue(
        outbox::Frozen {
            clouds: vec![],
            subject: "Retain".into(),
            sender: "a@test.invalid".into(),
            recipients: vec!["b@test.invalid".into()],
            message_id: "<queued@test.invalid>".into(),
            mime: mime.to_vec(),
        },
        None,
        None,
        outbox::Policy::Unconfigured,
        None,
    )?;
    let filler = root.join("fill");
    let mut f = fs::File::create_new(&filler)?;
    let block = [7; 4096];
    loop {
        match f.write_all(&block) {
            Ok(()) => {}
            Err(e) => {
                assert_eq!(e.raw_os_error(), Some(nix::libc::ENOSPC));
                break;
            }
        }
    }
    drop(f);
    let mut updated = original.clone();
    updated.revision = 2;
    updated.fields.body = "latest ".repeat(16384);
    assert!(drafts.queue(updated.clone()));
    let failure = drafts
        .drain()
        .expect_err("writing a full filesystem must fail");
    assert!(
        failure
            .downcast_ref::<rusqlite::Error>()
            .and_then(|e| e.sqlite_error_code())
            == Some(rusqlite::ErrorCode::DiskFull)
    );
    let failed_rebuild = inbox.repair_search_storage();
    assert!(
        failed_rebuild.is_err(),
        "rebuilding under ENOSPC must fail visibly"
    );
    fs::remove_file(filler)?;
    let (reopened, rows) = Store::open(root, Some("IMAP"), Some("SMTP"))?;
    assert_eq!(rows[0].fields.body, "confirmed");
    assert_eq!(
        STANDARD.decode(&reopened.attachments(&rows[0])?[0].content)?,
        b"draft payload"
    );
    assert_eq!(inbox.repair_search_storage()?.indexed, 1);
    assert_eq!(queue.payload(id)?.mime, mime);
    assert!(drafts.queue(updated));
    drafts.drain()?;
    assert_eq!(
        Store::open(root, Some("IMAP"), Some("SMTP"))?.1[0]
            .fields
            .body,
        "latest ".repeat(16384)
    );
    Ok(())
}

#[test]
fn rich_draft_restores_both_formats_and_freezes_related_bytes() {
    use crate::entities::rich_body::{self, Style, paste};
    use crate::features::transport;
    let root = tempdir().unwrap();
    let (db, _) = open(root.path());
    let id = Uuid::new_v4();
    let mut e = entry(id, 1, "");
    let edit = paste::html("<p><b>Rich report</b> · <em>Italic</em> <a href='https://example.test/review'>Review link</a></p><ol><li>Alpha</li><li>Beta</li></ol><img src='https://example.test/tracker' alt='Privacy'><script>Dangerous</script>").unwrap();
    e.fields.body = edit.body;
    e.fields.format = edit.format;
    e.fields.to = "plain-side@localhost, html-side@localhost".into();
    e.fields.cc.clear();
    e.fields.bcc.clear();
    let mut image = Attachment::from_bytes("old.png".into(), b"old".as_slice().into());
    let cid = image.id;
    image.inline = Some(cid);
    image.mime = Some("image/png".into());
    let begin = e.fields.body.len();
    e.fields.body += "[old.png]";
    e.fields
        .format
        .apply(begin..e.fields.body.len(), Style::Image(cid));
    e.fields.attachments.push(image);
    db.save(&e).unwrap();
    let png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAADwAAAAgCAIAAADBiozFAAAAPElEQVR4nO3OQQkAIAAAMbF/O1+2sYFfTxgswMbc6zvj+UA6TFpaOkBaWjpAWlo6QFpaOkBaWjpAWvriACDrmbWA/MEiAAAAAElFTkSuQmCC").unwrap();
    assert!(image::load_from_memory(&png).is_ok());
    let source = root.path().join("new.png");
    fs::write(&source, &png).unwrap();
    let mut replacement = Attachment::snapshot(&source, |_, _| {}).unwrap();
    replacement.inline = Some(cid);
    replacement.mime = Some("image/png".into());
    e.fields
        .format
        .replaced(begin..e.fields.body.len(), "[new.png]".len());
    e.fields.body.replace_range(begin.., "[new.png]");
    e.fields
        .format
        .apply(begin..e.fields.body.len(), Style::Image(cid));
    e.fields.attachments = vec![
        replacement,
        Attachment::from_bytes("ordinary.txt".into(), b"ordinary".as_slice().into()),
    ];
    e.revision += 1;
    db.save(&e).unwrap();
    fs::remove_file(source).unwrap();
    drop(db);
    let (db, rows) = open(root.path());
    let recovered = &rows[0];
    assert!(
        recovered
            .fields
            .attachments
            .iter()
            .all(|a| a.bytes.is_none())
    );
    assert_eq!(e.fields.format, recovered.fields.format);
    assert_eq!(
        db.snapshot_bytes(id, &recovered.fields.attachments[0])
            .unwrap(),
        png
    );
    let (plain, html) = recovered.fields.alternatives();
    let attachments = db.attachments(recovered).unwrap();
    let expected = rich_body::cid(cid);
    assert!(html.as_ref().unwrap().contains(&format!("cid:{expected}")));
    assert_eq!(attachments[0].cid.as_ref(), Some(&expected));
    assert_eq!(STANDARD.decode(&attachments[0].content).unwrap(), png);
    assert!(attachments[1].cid.is_none());
    if std::env::var_os("GDS_MAIL_RICH_LOOPBACK").is_some() {
        let account = transport::Account::Environment;
        assert_eq!(std::env::var("GDS_MAIL_SMTP_HOST").unwrap(), "127.0.0.1");
        let outgoing = transport::Outgoing {
            protection: Default::default(),
            identity: None,
            attachments,
            thread: Default::default(),
            to: e.fields.to.clone(),
            cc: String::new(),
            bcc: String::new(),
            subject: "Rich roundtrip".into(),
            plain,
            html,
        };
        let item = transport::queue_message(&account, &outgoing, None).unwrap();
        drop(outgoing);
        db.sent(id, 0).unwrap();
        drop(db);
        assert!(open(root.path()).1.is_empty());
        assert_eq!(
            transport::submit_queued(&account, item.id)
                .unwrap()
                .delivery,
            "accepted"
        );
    }
}

#[test]
fn opening_a_second_draft_store_preserves_the_first_connections_database_lock() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempdir().unwrap();
    let (editor, _) = open(dir.path());
    let mut first = editor.disk.lock().unwrap();
    let path = first.db.path().unwrap().to_owned();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let transaction = first.db.transaction().unwrap();
    transaction
        .query_row("SELECT COUNT(*) FROM drafts", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();

    // Outbox reconciliation opens a second Store while the editor is starting.
    // A separate process must still respect the original SQLite read transaction.
    let _outbox = crate::shared::data::open_private_database(Path::new(&path)).unwrap();
    let probe = std::process::Command::new("python3")
        .args([
            "-I",
            "-c",
            r#"
import sqlite3,sys
with sqlite3.connect(sys.argv[1],timeout=0) as db:
    try:
        db.execute("BEGIN EXCLUSIVE")
    except sqlite3.OperationalError as exc:
        if exc.sqlite_errorcode == sqlite3.SQLITE_BUSY:
            sys.exit(0)
        raise
    sys.exit("another process acquired an exclusive lock over the active draft transaction")
"#,
            &path,
        ])
        .output()
        .unwrap();
    assert!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    transaction.commit().unwrap();
}

#[test]
fn acknowledging_other_outbox_sources_leaves_drafts_untouched() {
    let dir = tempdir().unwrap();
    let (db, _) = open(dir.path());
    let id = Uuid::new_v4();
    let entry = entry(id, 1, "local draft");
    db.save(&entry).unwrap();
    for prefix in ["extension:org.example.receipt:", "mdn:", "meeting:"] {
        assert!(!db.acknowledge_source(&format!("{prefix}{id}")).unwrap());
    }
    assert!(
        !db.acknowledge_source(&format!("{id}:not-a-digest"))
            .unwrap()
    );
    assert!(
        db.acknowledge_source(&Store::source(id, &entry.fields).unwrap())
            .unwrap()
    );
}
