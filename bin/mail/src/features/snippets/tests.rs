use super::*;
use crate::entities::snippet::Snippet;
use crate::features::draft::text::History;

#[test]
fn named_slots_are_literal_repeatable_and_optional() {
    let body = "你好 {{姓名}}，{{主题}}\n{{ 姓名 }}：{{保留}} {{未闭合";
    let mut values = BTreeMap::new();
    values.insert("姓名".to_owned(), "林知".to_owned());
    values.insert("主题".to_owned(), "{{姓名}}".to_owned());
    assert_eq!(names(body), ["姓名", "主题", "保留"]);
    assert_eq!(
        fill(body, &values),
        "你好 林知，{{姓名}}\n林知：{{保留}} {{未闭合"
    );
}

#[test]
fn insertion_and_undo_preserve_selected_unicode_text_and_later_edits() {
    let mut history = History::default();
    let start = "开头".len();
    let original = "开头🚄结束";
    let range = start..start + "🚄".len();
    let (changed, caret) = history.insert(original.into(), range.clone(), "片段".into());
    assert_eq!(changed, "开头片段结束");
    assert_eq!(caret.end, "开头片段".len());
    assert!(history.step(changed.clone() + "!", false).is_none());
    let (restored, selection) = history.step(changed.clone(), false).unwrap();
    assert_eq!(restored, original);
    assert_eq!(selection, range);
    assert_eq!(history.step(restored, true).unwrap().0, changed);
}

#[test]
fn account_library_edits_are_versioned_and_inserted_text_survives_deletion() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let a = Library::open(dir.path(), "A".into())?;
    let b = Library::open(dir.path(), "B".into())?;
    let mut entry = Snippet::new("欢迎 {{姓名}}".into());
    entry.title = "内容".into();
    a.save(&entry)?;
    let mut saved = a.list()?.pop().unwrap();
    let stale = saved.clone();
    let draft = fill(
        &saved.body,
        &BTreeMap::from([("姓名".into(), "林知".into())]),
    );
    b.save(&entry)?;
    saved.title = "更名".into();
    saved.body = "另一封".into();
    a.save(&saved)?;
    assert!(a.delete(&stale).is_err());
    assert!(a.save(&stale).is_err());
    let reopened = Library::open(dir.path(), "A".into())?;
    reopened.delete(&reopened.list()?.pop().unwrap())?;
    assert!(a.list()?.is_empty());
    assert_eq!(b.list()?[0].body, "欢迎 {{姓名}}");
    assert_eq!(draft, "欢迎 林知");
    Ok(())
}
