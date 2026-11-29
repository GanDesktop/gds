use super::*;
use crate::entities::inbox::Update;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
fn update(epoch: u32, uid: u32, sender: &str, subject: &str) -> Result<Update> {
    let raw =
        format!("From: {sender}\r\nSubject: {subject}\r\nMessage-ID: <same@localhost>\r\n\r\n");
    Ok(serde_json::from_value(
        json!({"epoch":epoch,"count":uid,"older":false,"page_uids":[uid],"checkpoint":uid,"flags":{},"deleted":[],"headers":[{"uid":uid,"header":STANDARD.encode(&raw),"size":raw.len(),"flags":[]}],"bodies":[]}),
    )?)
}
#[test]
fn corrections_replace_evidence_and_late_allowlisting_cancels_only_automatic_moves() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("inbox");
    let mut db = Store::open(&path)?;
    for account in ["work", "home"] {
        db.apply_update(
            account,
            "INBOX",
            &update(9, 1, "offer@localhost", "限定免费礼品")?,
        )?;
    }
    let first = db.junk_mark("work", "INBOX", 9, &[1], Verdict::Junk, Some("Spam"))?;
    assert_eq!(
        db.junk_mark("work", "INBOX", 9, &[1], Verdict::Junk, Some("Spam"))?[0].id,
        first[0].id
    );
    assert!(!db.junk_status("work")?.enabled);
    db.junk_enable("work", true)?;
    for account in ["work", "home"] {
        db.receive_update(
            account,
            "INBOX",
            &update(9, 2, "other@localhost", "限定免费礼品商店")?,
            Some(1),
        )?;
    }
    drop(db);
    let mut db = Store::open(&path)?;
    assert!(db.junk_has_arrivals("work")? && !db.junk_has_arrivals("home")?);
    db.junk_arrivals("work", Some("Spam"))?;
    let auto = db.actions("work")?.pop().unwrap();
    assert!(auto.id != first[0].id && db.junk_may_move("work", &auto, || Ok(Some("Spam".into())))?);
    db.junk_trust("work", "other@LOCALHOST", true)?;
    assert!(!db.junk_may_move("work", &auto, || Ok(Some("Spam".into())))?);
    assert!(db.junk_may_move("work", &first[0], || panic!(
        "manual action does not re-resolve the role"
    ))?);
    db.junk_mark("work", "INBOX", 9, &[1], Verdict::Good, Some("Spam"))?;
    let status = db.junk_status("work")?;
    assert_eq!((status.junk, status.good), (0, 1));
    assert!(db.pending_actions("work")?.is_empty());
    assert!(
        db.junk_mark("work", "INBOX", 99, &[1], Verdict::Junk, Some("Spam"))
            .is_err()
    );
    let status = db.junk_status("home")?;
    assert!(
        status.allow.is_empty() && status.junk == 0 && status.good == 0 && status.held.is_empty()
    );
    Ok(())
}
#[test]
fn originals_expire_without_removing_server_actions_and_are_account_private() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Store::open(&dir.path().join("db"))?;
    db.apply_update("a", "INBOX", &update(1, 1, "x@localhost", "test")?)?;
    let id = db.junk_mark("a", "INBOX", 1, &[1], Verdict::Junk, Some("Junk"))?[0].id;
    assert!(db.junk_needs_original("a", id)?);
    db.junk_save_original("a", id, &mut std::io::Cursor::new(b"original"))?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut db.junk_original("a", id)?, &mut bytes)?;
    assert_eq!(bytes, b"original");
    assert!(db.junk_original("b", id).is_err());
    db.db
        .execute("UPDATE mail_junk_quarantine SET expires=unixepoch()-1", [])?;
    assert!(db.junk_original("a", id).is_err());
    assert!(db.junk_status("a")?.held.is_empty());
    assert!(db.db.query_row(
        "SELECT original IS NULL FROM mail_junk_quarantine",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    assert_eq!(db.pending_actions("a")?.len(), 1);
    Ok(())
}
