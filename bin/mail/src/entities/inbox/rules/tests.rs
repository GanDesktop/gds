use super::*;
use crate::entities::inbox::{RawMessage, Update};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;

fn update(epoch: u32, uid: u32) -> Result<Update> {
    let raw=b"From: Example <from@localhost>\r\nCc: audit@localhost\r\nSubject: =?UTF-8?B?6LSm5Y2V?=\r\nMessage-ID: <same@localhost>\r\n\r\n";
    Ok(serde_json::from_value(
        json!({"epoch":epoch,"count":1,"older":false,"page_uids":[uid],"checkpoint":uid,"flags":{},"deleted":[],"headers":[{"uid":uid,"header":STANDARD.encode(raw),"size":raw.len(),"flags":[]}],"bodies":[]}),
    )?)
}
fn rule() -> Definition {
    Definition {
        name: "账单".into(),
        subject: "账单".into(),
        action: Effect::Tag("财务".into()),
        ..Default::default()
    }
}
#[test]
fn ingestion_rolls_back_checkpoint_action_and_receipt_together() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("inbox");
    let mut store = Store::open(&path)?;
    store.save_rule("one", None, rule(), true)?;
    store.apply_update("one", "INBOX", &update(10, 1)?)?;
    store.db.execute_batch("CREATE TRIGGER block_run BEFORE INSERT ON mail_rule_runs BEGIN SELECT RAISE(ABORT,'fixture crash'); END")?;
    assert!(
        store
            .receive_update("one", "INBOX", &update(10, 2)?, Some(1))
            .is_err()
    );
    assert_eq!(store.known("one", "INBOX")?.checkpoint, Some(1));
    assert!(store.actions("one")?.is_empty());
    store.db.execute_batch("DROP TRIGGER block_run")?;
    drop(store);
    let mut store = Store::open(&path)?;
    for uid in [2, 2, 3] {
        store.receive_update("one", "INBOX", &update(10, uid)?, Some(1))?;
    }
    let runs = store.rule_runs("one")?;
    assert_eq!(runs.len(), 2);
    assert!(runs.iter().all(|r| r.state == "applied"));
    assert_eq!(store.actions("one")?.len(), 2);
    Ok(())
}
#[test]
fn epoch_uid_and_previous_preview_cannot_retarget_another_letter() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("inbox"))?;
    store.save_rule("a", None, rule(), true)?;
    store.apply_update("a", "INBOX", &update(5, 9)?)?;
    let plan = store.preview_rules("a", "inbox")?;
    assert_eq!(plan.hits.len(), 1);
    store.apply_update("a", "INBOX", &update(6, 9)?)?;
    assert!(store.apply_rules("a", &plan.id).is_err());
    assert!(store.apply_rules("b", &plan.id).is_err());
    let plan = store.preview_rules("a", "INBOX")?;
    store
        .db
        .execute("DELETE FROM imap_headers WHERE account='a' AND uid=9", [])?;
    assert_eq!(store.apply_rules("a", &plan.id)?.skipped, 1);
    assert_eq!(store.rule_runs("a")?[0].state, "skipped");
    assert!(store.actions("a")?.is_empty());
    Ok(())
}
#[test]
fn legacy_empty_headers_match_full_original_and_purge_is_account_scoped() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("db"))?;
    for a in ["a", "b"] {
        store.save_rule(a, None, rule(), true)?;
        store.apply_page(
            a,
            "INBOX",
            8,
            1,
            &[RawMessage {
                uid: 1,
                raw: "Subject: 账单\r\n\r\n".as_bytes().to_vec(),
            }],
        )?;
        store
            .db
            .execute("UPDATE imap_headers SET header=X'' WHERE account=?", [a])?;
        let preview = store.preview_rules(a, "INBOX")?;
        assert_eq!(preview.hits.len(), 1);
        store.apply_rules(a, &preview.id)?;
    }
    store.purge_received("a")?;
    assert!(store.rules("a")?.is_empty());
    assert!(store.rule_runs("a")?.is_empty());
    assert_eq!(store.rule_runs("b")?.len(), 1);
    Ok(())
}
