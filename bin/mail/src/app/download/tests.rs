use crate::entities::inbox::{Store, download::Policy};
use crate::{
    entities::{attachment::Attachment, inbox::RawMessage},
    features::draft,
};
use anyhow::Result;
use uuid::Uuid;

const PLAIN:&[u8]=b"From: peer@example.test\r\nSubject: retained\r\nReferences: <thread@example.test>\r\n\r\nbody";
const WITH_FILE:&[u8]=b"MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=x\r\nSubject: retained\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nbody\r\n--x\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=test.txt\r\n\r\nvaluable attachment\r\n--x--\r\n";

#[test]
fn cleaning_keeps_envelopes_offline_pins_other_accounts_and_draft_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (drafts, _) = draft::Store::open(dir.path(), Some("self"), Some("self"))?;
    let snapshot =
        Attachment::from_bytes("test.txt".into(), b"costly local file".as_slice().into());
    let entry = draft::Entry {
        id: Uuid::new_v4(),
        revision: 1,
        fields: draft::Fields {
            attachments: vec![snapshot],
            ..Default::default()
        },
    };
    drafts.save(&entry)?;
    drop(drafts);
    let mut store = Store::open(&dir.path().join("inbox.sqlite3"))?;
    for (account, folder, raw) in [
        ("self", "INBOX", PLAIN),
        ("self", "Fixed", WITH_FILE),
        ("self", "Work", WITH_FILE),
        ("other", "Work", WITH_FILE),
    ] {
        store.apply_page(
            account,
            folder,
            1,
            1,
            &[RawMessage {
                uid: 1,
                raw: raw.to_vec(),
            }],
        )?;
    }
    store.set_download_rule(
        "self",
        "Fixed",
        Some(&Policy {
            pin: true,
            ..Default::default()
        }),
    )?;
    store.set_download_rule(
        "self",
        "Work",
        Some(&Policy {
            attachment_budget: Some(0),
            ..Default::default()
        }),
    )?;
    let measured = store.download_usage("self", "Work")?;
    assert_eq!(measured.body + measured.attachment, WITH_FILE.len() as i64);
    assert!(measured.attachment > 15 && measured.body > 20);
    for item in store.eviction_candidates("self")? {
        assert_eq!(item.folder, "Work");
        assert!(store.evict_confirmed("self", &item)?);
    }
    assert!(store.raw_body("self", "Work", 1, 1)?.is_none());
    assert!(store.raw_body("other", "Work", 1, 1)?.is_some());
    assert!(store.raw_body("self", "Fixed", 1, 1)?.is_some());
    assert!(store.evict_bodies("self", "Fixed").is_err());
    let page = store
        .cached_page("self", "Work", None, 20)?
        .expect("cached Work page");
    assert!(
        !page.items[0].complete
            && String::from_utf8_lossy(&page.items[0].raw).contains("Subject: retained")
    );
    assert_eq!(store.skipped_uids("self", "Work", Some(1), None)?, vec![1]);
    store.set_download_rule("self", "Work", None)?;
    assert!(
        store
            .skipped_uids("self", "Work", Some(1), None)?
            .is_empty()
    );
    let (drafts, entries) = draft::Store::open(dir.path(), Some("self"), Some("self"))?;
    let files = drafts.attachments(&entries[0])?;
    assert_eq!(files[0].content, "Y29zdGx5IGxvY2FsIGZpbGU=");
    Ok(())
}

#[test]
fn folder_limit_is_enforced_before_account_limit_and_does_not_remove_extra_mail() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("inbox"))?;
    for folder in ["A-unrestricted", "Z-over-limit"] {
        store.apply_page(
            "self",
            folder,
            1,
            1,
            &[RawMessage {
                uid: 1,
                raw: PLAIN.to_vec(),
            }],
        )?;
    }
    store.set_download_rule(
        "self",
        "",
        Some(&Policy {
            body_budget: Some(PLAIN.len() as i64),
            ..Default::default()
        }),
    )?;
    store.set_download_rule(
        "self",
        "Z-over-limit",
        Some(&Policy {
            body_budget: Some(0),
            ..Default::default()
        }),
    )?;
    let victims = store.eviction_candidates("self")?;
    assert_eq!(victims.len(), 1);
    assert_eq!(victims[0].folder, "Z-over-limit");
    Ok(())
}

#[test]
fn on_demand_original_displays_when_no_disk_budget_is_available() -> Result<()> {
    use crate::{entities::message::Message, features::transport::Page};
    let mut header = Message::parse(b"Subject: retained\r\n\r\n")?;
    header.body_cached = false;
    header.remote_id = Some((10, 2));
    header.flags = vec![r"\Seen".into()];
    let mut page = Page {
        messages: vec![header],
        next_before: None,
        uid_validity: 10,
        mailbox_count: 1,
        skipped: 0,
        unavailable_pins: vec![],
    };
    page.display_original(10, 2, WITH_FILE)?;
    assert!(page.messages[0].body_cached);
    assert_eq!(page.messages[0].attachments[0].name, "test.txt");
    assert_eq!(page.messages[0].flags, [r"\Seen"]);
    Ok(())
}
