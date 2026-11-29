use super::*;
use crate::entities::contacts::Kind;
use anyhow::Result;
use tempfile::tempdir;

#[test]
fn memberships_survive_edits_and_stale_edits_cannot_restore_a_removed_address() -> Result<()> {
    let data = tempdir()?;
    let mut db = Book::open(data.path())?;
    let person = db.save_person(
        None,
        "陈明",
        &["home@example.test".into(), "work@example.test".into()],
    )?;
    db.save_person(None, "陈明", &["other@example.test".into()])?;
    let book = db.catalogue()?;
    let old = book.people.iter().find(|p| p.id == person).unwrap();
    let home = old.addresses[0].id.clone();
    let work = old.addresses[1].id.clone();
    let team = db.save_group(None, "项目", &[work.clone(), home.clone()])?;
    db.save_person(
        Some((&person, old.revision)),
        "陈明（项目）",
        &["work@example.test".into()],
    )?;
    let after = db.catalogue()?;
    assert_eq!(
        after.groups[0].members.as_slice(),
        std::slice::from_ref(&work)
    );
    assert_eq!(after.groups[0].revision, 2);
    assert!(
        db.save_group(Some((&team, 1)), "outdated", &[home])
            .is_err()
    );
    assert!(
        db.save_person(
            Some((&person, old.revision)),
            "old",
            &["new@example.test".into()]
        )
        .is_err()
    );
    assert!(
        db.save_person(Some((&person, 2)), "invalid", &["not an address".into()])
            .is_err()
    );
    let directory = Directory {
        catalogue: after,
        ..Default::default()
    };
    assert_eq!(directory.suggest("陈明", 10).len(), 2);
    assert_eq!(directory.group(&[work])[0].email, "work@example.test");
    db.remove(Kind::Person, &person, 2)?;
    assert!(db.catalogue()?.groups[0].members.is_empty());
    Ok(())
}
#[test]
fn suppressions_survive_reopen_and_only_apply_to_the_current_sender() -> Result<()> {
    let data = tempdir()?;
    let db = Book::open(data.path())?;
    let key = email_key("me@例子.test");
    db.hide("one", &key)?;
    drop(db);
    let db = Book::open(data.path())?;
    let address = "me@例子.test".to_owned();
    let directory = |owner: &str| -> Result<Directory> {
        Ok(Directory {
            hidden: db.hidden(owner)?,
            recent: vec![address.clone()],
            ..Default::default()
        })
    };
    assert!(directory("one")?.suggest("例子", 10).is_empty());
    assert_eq!(directory("two")?.suggest("例子", 10).len(), 1);
    db.unhide("one", &key)?;
    assert_eq!(directory("one")?.suggest("例子", 10).len(), 1);
    Ok(())
}
#[test]
fn replace_the_edited_address_without_disturbing_the_others() {
    let value = "\"李, 梅\" <first@example.test>, 陈, last@example.test";
    let range = token(value, value.find('陈').unwrap() + 3);
    assert_eq!(&value[range.clone()], "陈");
    let replacement = Mailbox {
        name: "陈, 明".into(),
        email: "middle@example.test".into(),
    };
    let (updated, caret) = insert(value, &range, &[replacement]);
    assert_eq!(
        updated,
        "\"李, 梅\" <first@example.test>, \"陈, 明\" <middle@example.test>, last@example.test"
    );
    assert_eq!(&updated[caret..], ", last@example.test");
    assert_eq!(&value[token(value, 3)], "\"李, 梅\" <first@example.test>");
}
