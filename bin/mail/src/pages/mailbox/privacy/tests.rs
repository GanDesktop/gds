use super::*;
use crate::entities::privacy::Store;
use std::path::Path;
use zgui::reactive::{Mounted, install};

fn window(changes: Trigger, account: &str, database: &Path) -> (Mounted, Memo<Policy>) {
    let root = Mounted::new();
    let path = database.to_path_buf();
    let policy = root.with(|| {
        watch_policy(
            StoredValue::new(Some(account.to_owned())),
            changes,
            move |key| Store::open(&path)?.load(key),
        )
    });
    (root, policy)
}

#[test]
fn policy_updates_reach_only_windows_of_the_owning_app_and_account() -> anyhow::Result<()> {
    install().ok();
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("policies.sqlite3");
    let database = Store::open(&path)?;
    let app = Mounted::new();
    let other_app = Mounted::new();
    let changes = app.with(Trigger::new);
    let independent = other_app.with(Trigger::new);
    let (first, inbox) = window(changes, "account-a", &path);
    let (_second, document) = window(changes, "account-a", &path);
    let (_third, different_account) = window(changes, "account-b", &path);
    // Deliberately point both applications at the same backing file to catch cross-app invalidation.
    let (_fourth, external) = window(independent, "account-a", &path);
    for policy in [inbox, document, different_account, external] {
        assert!(policy.get_untracked().rules.is_empty());
    }

    let rule = (Scope::Address, String::from("alice@example.test"));
    rusqlite::Connection::open(&path)?.execute(
        "INSERT INTO image_rule(account,scope,value) VALUES ('account-a',0,?)",
        [&rule.1],
    )?;
    changes.notify();
    assert!(inbox.get_untracked().rules.contains(&rule));
    assert!(document.get_untracked().rules.contains(&rule));
    assert!(different_account.get_untracked().rules.is_empty());
    assert!(external.get_untracked().rules.is_empty());

    first.unmount();
    database.remove_rule("account-a", rule.0, &rule.1)?;
    changes.notify();
    assert!(inbox.try_get_untracked().is_none());
    assert!(document.get_untracked().rules.is_empty());
    assert!(external.get_untracked().rules.is_empty());
    Ok(())
}
