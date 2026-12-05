use super::*;

#[test]
fn saved_searches_keep_their_origin_and_reject_stale_edits() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("queries.sqlite3");
    let store = Library::open(&path)?;
    let query = Definition {
        phrase: "报销".into(),
        criteria: Criteria {
            unread: true,
            ..Criteria::default()
        },
        origin: Origin::Account {
            profile: Uuid::new_v4().to_string(),
            folder: Some("报表".into()),
        },
    };
    let prior = store.save(None, "财务", query.clone())?;
    drop(store);
    let fresh = Library::open(&path)?;
    let mut entries = fresh.list()?;
    assert_eq!(entries.len(), 1);
    let mut restored = entries.remove(0);
    assert_eq!(
        serde_json::to_value(&restored.query)?,
        serde_json::to_value(query)?
    );
    restored.query.criteria.attachments = true;
    let changed = fresh.save(Some(&restored), "有附件的报销", restored.query.clone())?;
    assert_eq!(prior.id, changed.id);
    assert!(
        fresh
            .save(Some(&prior), "已过期", prior.query.clone())
            .is_err()
    );
    assert!(fresh.remove(&prior).is_err());
    assert!(fresh.list()?[0].query.criteria.attachments);
    fresh.remove(&changed)?;
    assert!(fresh.list()?.is_empty());
    Ok(())
}
