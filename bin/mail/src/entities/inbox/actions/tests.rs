use super::*;
use crate::entities::inbox::Update;

fn seed(store: &mut Store, account: &str) -> Result<()> {
    let update: Update = serde_json::from_value(
        serde_json::json!({"epoch":7,"count":2,"older":false,"page_uids":[2,1],
        "flags":{},"deleted":[],"headers":[
            {"uid":1,"size":17,"header":"U3ViamVjdDogQQ0KDQo=","flags":["\\Flagged"]},
            {"uid":2,"size":17,"header":"U3ViamVjdDogQg0KDQo=","flags":[]}],"bodies":[]}),
    )?;
    store.apply_update(account, "INBOX", &update)
}

#[test]
fn intent_survives_remote_flag_refresh_and_interrupted_copies_are_never_replayed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("cache");
    let mut store = Store::open(&path)?;
    seed(&mut store, "work")?;
    seed(&mut store, "other")?;
    let read = store
        .enqueue("work", "INBOX", 7, &[1, 1], &Action::Seen(true))?
        .remove(0);
    let copy = store
        .enqueue("work", "INBOX", 7, &[2], &Action::Copy("Projects".into()))?
        .remove(0);
    let opposite = store
        .enqueue("work", "INBOX", 7, &[1], &Action::Seen(false))?
        .remove(0);
    assert!(store.begin_action("work", read.id)?);
    assert!(!store.begin_action("work", opposite.id)?);
    assert!(store.begin_action("work", copy.id)?);
    drop(store);
    let mut store = Store::open(&path)?;
    store.recover_actions("work")?;
    assert_eq!(store.action("work", copy.id)?.state, State::Uncertain);
    assert!(store.retry_action("work", copy.id).is_err());
    assert!(!store.begin_action("work", copy.id)?);
    let later = store
        .enqueue("work", "INBOX", 7, &[2], &Action::Seen(true))?
        .remove(0);
    assert!(!store.begin_action("work", later.id)?);
    assert!(store.acknowledge_action("work", copy.id)?.reviewed);
    assert!(store.begin_action("work", later.id)?);
    assert!(store.retry_action("work", copy.id).is_err());
    assert_eq!(store.action("work", read.id)?.state, State::Pending);
    let refreshed: Update = serde_json::from_value(
        serde_json::json!({"epoch":7,"count":2,"older":false,"page_uids":[2,1],
        "flags":{"1":["\\Seen","\\Flagged","OtherClient"]},"deleted":[],"headers":[],"bodies":[]}),
    )?;
    store.apply_update("work", "INBOX", &refreshed)?;
    let page = store.cached_page("work", "INBOX", None, 20)?.unwrap();
    assert_eq!(page.items[1].flags, ["\\Flagged", "OtherClient"]);
    let other = store.cached_page("other", "INBOX", None, 20)?.unwrap();
    assert_eq!(other.items[1].flags, ["\\Flagged"]);
    assert!(store.actions("other")?.is_empty());
    Ok(())
}
