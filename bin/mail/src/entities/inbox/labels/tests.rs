use super::*;
use crate::entities::inbox::{Update, actions::State};
use serde_json::json;

fn sync(
    store: &mut Store,
    account: &str,
    folder: &str,
    epoch: u32,
    uid: u32,
    id: Option<&str>,
) -> Result<()> {
    let mut data = json!({"epoch":epoch,"count":1,"older":false,"page_uids":[uid],"flags":{},"deleted":[],
        "headers":[{"uid":uid,"size":17,"header":"U3ViamVjdDogQQ0KDQo=","flags":[]}],"bodies":[]});
    data["label_policy"] = json!({"gmail":true,"writable":true,"permanent":["\\*"]});
    if let Some(id) = id {
        data["gmail"] = json!({uid.to_string():{"msgid":id,"labels":["Shared"]}});
    }
    store.apply_update(account, folder, &serde_json::from_value::<Update>(data)?)
}

#[test]
fn provider_identity_merges_existing_local_tags_and_offline_intent_across_folders() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("cache");
    let mut store = Store::open(&path)?;
    let provider = "18446744073709551615";
    sync(&mut store, "a", "INBOX", 8, 41, Some(provider))?;
    sync(&mut store, "a", "Work", 9, 3, None)?;
    store.enqueue("a", "Work", 9, &[3], &change(Scope::Local, "个人", true)?)?;
    sync(&mut store, "a", "Work", 9, 3, Some(provider))?;
    let p = store.enqueue("a", "INBOX", 8, &[41], &change(Scope::Gmail, "G", true)?)?;
    assert_eq!(p[0].state, State::Pending);
    drop(store);
    let mut store = Store::open(&path)?;
    let tags = store.tags("a", "Work", 9, 3)?;
    assert!(tags.iter().any(|t| t.name == "G" && t.pending));
    assert!(
        store
            .tags("a", "INBOX", 8, 41)?
            .iter()
            .any(|t| t.name == "个人")
    );
    store.enqueue("a", "INBOX", 8, &[41], &change(Scope::Keyword, "K", true)?)?;
    assert!(!store.tags("a", "Work", 9, 3)?.iter().any(|t| t.name == "k"));
    sync(&mut store, "other", "INBOX", 8, 41, Some(provider))?;
    assert!(
        !store
            .tags("other", "INBOX", 8, 41)?
            .iter()
            .any(|t| t.name == "G" || t.name == "个人")
    );
    // A new mailbox generation with a reused UID is an independent letter.
    sync(
        &mut store,
        "a",
        "INBOX",
        10,
        41,
        Some("18446744073709551614"),
    )?;
    assert!(
        !store
            .tags("a", "INBOX", 10, 41)?
            .iter()
            .any(|t| t.name == "G" || t.name == "个人")
    );
    assert!(
        store
            .tags("a", "Work", 9, 3)?
            .iter()
            .any(|t| t.name == "个人")
    );
    store.purge_received("a")?;
    let n: i64 = store.db.query_row(
        "SELECT count(*) FROM gmail_letters WHERE account='a'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(n, 0);
    Ok(())
}

#[test]
fn supported_keyword_replay_preserves_order_if_permissions_change_offline() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut store = Store::open(&d.path().join("cache"))?;
    sync(&mut store, "a", "INBOX", 7, 1, None)?;
    let add = store
        .enqueue(
            "a",
            "INBOX",
            7,
            &[1],
            &change(Scope::Keyword, "project", true)?,
        )?
        .remove(0);
    store
        .db
        .execute("UPDATE imap_label_policy SET permanent='[]'", [])?;
    let remove = store
        .enqueue(
            "a",
            "INBOX",
            7,
            &[1],
            &change(Scope::Keyword, "project", false)?,
        )?
        .remove(0);
    assert_eq!(remove.state, State::Pending);
    for e in [add, remove] {
        assert!(store.begin_action("a", e.id)?);
        let outcome = serde_json::from_value(json!({"state":"applied","local_only":true}))?;
        store.finish_action("a", &e, &outcome)?;
    }
    assert!(store.tags("a", "INBOX", 7, 1)?.is_empty());
    Ok(())
}
