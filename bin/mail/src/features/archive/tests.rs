use super::*;
use crate::entities::archive::Archive;
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::PathBuf,
};
use tempfile::tempdir;

fn bytes(n: usize, end: &str) -> Vec<u8> {
    format!("From: sender@example.invalid\r\nSubject: 项目 {n}\r\nDate: Fri, 7 Feb 2025 15:00:00 +0800\r\nMessage-ID: <shared@example.invalid>\r\nContent-Type: text/plain; charset=UTF-8\r\n\r\n中文\r\nFrom one\n>From two\r\n>>From three{end}").into_bytes()
}
fn read_bytes(db: &Archive, id: &str) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    db.raw(id)?.read_to_end(&mut data)?;
    Ok(data)
}
#[test]
fn local_originals_survive_restore_with_stable_ids_and_atomic_conflict_detection() -> Result<()> {
    let tmp = tempdir()?;
    let root = tmp.path();
    let mut db = Archive::open(&root.join("local.db"))?;
    let folder = db.create("仅在本机")?;
    let empty = db.create("Empty")?;
    let raw = bytes(1, "");
    let mut file = Cursor::new(&raw);
    let first = db.put(&folder, &mut file, "Inbox #4", Some("remote-1"), &|| true)?;
    let second = db.put(&folder, &mut file, "Inbox #5", Some("remote-2"), &|| true)?;
    assert_ne!(first.id, second.id);
    assert_eq!(first.id, db.remote_copy(&folder, "remote-1")?.unwrap());
    assert!(
        db.put(&folder, &mut file, "incoming.eml", None, &|| true)?
            .duplicate
    );
    let other = db.put(
        &folder,
        &mut Cursor::new(bytes(2, "")),
        "same-message-id.eml",
        None,
        &|| true,
    )?;
    let snap = root.join("snapshot.db");
    db.backup(&snap)?;
    assert!(db.backup(&snap).is_err());
    drop(db);
    let mut target = Archive::open(&root.join("target.db"))?;
    assert_eq!(target.restore(&snap)?, 3);
    assert_eq!(target.restore(&snap)?, 0);
    assert_eq!(read_bytes(&target, &first.id)?, raw);
    assert_eq!(read_bytes(&target, &other.id)?, bytes(2, ""));
    assert!(target.letters(&empty, 0, 10)?.is_empty());
    let stats = target.folders()?;
    assert_eq!(stats.iter().find(|f| f.id == folder).unwrap().messages, 3);
    let broken = root.join("bad.db");
    fs::copy(&snap, &broken)?;
    let db = rusqlite::Connection::open(&broken)?;
    db.execute("UPDATE objects SET raw=zeroblob(size)", [])?;
    drop(db);
    assert!(target.restore(&broken).is_err());
    assert_eq!(read_bytes(&target, &first.id)?, raw);
    let mut conflicting = Archive::open(&root.join("conflict.db"))?;
    conflicting.create("Empty")?;
    assert!(conflicting.restore(&snap).is_err());
    assert_eq!(conflicting.folders()?.len(), 1);
    Ok(())
}
#[test]
fn mbox_roundtrip_resumes_both_directions_and_preserves_raw_line_endings() -> Result<()> {
    let tmp = tempdir()?;
    let root = tmp.path();
    let mut db = Archive::open(&root.join("local.db"))?;
    let from = db.create("from")?;
    let to = db.create("to")?;
    let mut originals = vec![];
    for (i, end) in ["", "\n", "\r\n", "\n\n", "\r\n\r\n"]
        .into_iter()
        .enumerate()
    {
        let raw = bytes(i, end);
        db.put(&from, &mut Cursor::new(&raw), "source", None, &|| true)?;
        originals.push(raw);
    }
    let mbox = root.join("中文.mbox");
    let cancelled = export(&db, &from, &mbox, true, &|| {
        let stage = root.join("local-mail-transfers");
        !fs::read_dir(stage)
            .ok()
            .and_then(|mut e| e.next())
            .and_then(Result::ok)
            .is_some_and(|e| e.path().join("position.json").exists())
    })?;
    assert!(cancelled.cancelled);
    assert!(!mbox.exists());
    let done = export(&db, &from, &mbox, true, &|| true)?;
    assert!(done.failures.is_empty(), "{done:?}");
    assert_eq!(done.completed, 5);
    assert_eq!(done.resumed_after, 1);
    let file = fs::read_to_string(&mbox)?;
    assert!(file.contains("Fri Feb  7 07:00:00 2025"));
    assert!(file.contains("\n>From one\n>>From two\r\n>>>From three"));
    let inspect = rusqlite::Connection::open(root.join("local.db"))?;
    let start = import(&mut db, &to, std::slice::from_ref(&mbox), &|| {
        inspect
            .query_row("SELECT coalesce(max(ordinal),0) FROM imports", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
            < 2
    })?;
    assert!(start.cancelled);
    drop(inspect);
    let end = import(&mut db, &to, std::slice::from_ref(&mbox), &|| true)?;
    assert_eq!(end.resumed_after, 2);
    assert_eq!(end.completed, 3);
    assert!(end.failures.is_empty());
    assert_eq!(
        import(&mut db, &to, std::slice::from_ref(&mbox), &|| true)?
            .duplicates
            .len(),
        5
    );
    let members = db.members(&to)?;
    for ((id, _, _), raw) in members.iter().zip(originals) {
        assert_eq!(read_bytes(&db, id)?, raw);
    }
    let dir = root.join("EMLs");
    assert_eq!(export(&db, &to, &dir, false, &|| true)?.completed, 5);
    let existing = dir.join(format!("{}.eml", members[0].0));
    fs::write(&existing, b"edited")?;
    let report = export(&db, &to, &dir, false, &|| true)?;
    assert_eq!(report.duplicates.len(), 4);
    assert_eq!(report.failures.len(), 1);
    assert_eq!(fs::read(existing)?, b"edited");
    Ok(())
}
#[test]
fn mixed_import_reports_bad_sources_and_preserves_nested_attachments() -> Result<()> {
    let tmp = tempdir()?;
    let root = tmp.path();
    let mut db = Archive::open(&root.join("local.db"))?;
    let folder = db.create("local")?;
    let fixture = include_bytes!("../../../../../examples/mail-reader/assets/ticket.eml");
    let raw = [
        b"From: x@localhost\r\nDate: Sat, 29 Nov 2025 00:00:00 +0000\r\nContent-Type: message/rfc822\r\nContent-Disposition: attachment; filename=original.eml\r\n\r\n".as_slice(),
        fixture,
    ]
    .concat();
    let path = root.join("nested.eml");
    fs::write(&path, &raw)?;
    let bad = root.join("broken.eml");
    fs::File::create(&bad)?.write_all(b"")?;
    let inputs: Vec<PathBuf> = vec![path.clone(), path, bad, root.join("missing.eml")];
    let report = import(&mut db, &folder, &inputs, &|| true)?;
    assert_eq!(
        (
            report.completed,
            report.duplicates.len(),
            report.failures.len()
        ),
        (1, 1, 2)
    );
    assert_eq!(read_bytes(&db, &db.members(&folder)?[0].0)?, raw);
    let destination = db.create("Imported mbox")?;
    let mbox = root.join("nested.mbox");
    assert_eq!(export(&db, &folder, &mbox, true, &|| true)?.completed, 1);
    assert_eq!(
        import(&mut db, &destination, &[mbox], &|| true)?.completed,
        1
    );
    assert_eq!(read_bytes(&db, &db.members(&destination)?[0].0)?, raw);
    Ok(())
}
