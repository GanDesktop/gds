use super::*;

#[test]
fn resolve_requires_one_selectable_destination_and_preserves_explicit_choices() {
    let folder = |name: &str, selectable: bool| Folder {
        name: name.into(),
        selectable,
        delimiter: Some("/".into()),
        subscribed: None,
        gmail_all_mail: false,
        flags: vec![r"\aRchive".into()],
    };
    let mut folders = vec![
        folder("INBOX", true),
        folder("Parent", false),
        folder("Archive A", true),
    ];
    let mut mappings = Mappings::new();
    assert_eq!(
        resolve(&mappings, &folders, Role::Archive).as_deref(),
        Some("Archive A")
    );
    folders.push(folder("Archive B", true));
    assert_eq!(resolve(&mappings, &folders, Role::Archive), None);
    mappings.insert(Role::Archive, "Archive B".into());
    assert_eq!(
        resolve(&mappings, &folders, Role::Archive).as_deref(),
        Some("Archive B")
    );
    folders.pop();
    assert_eq!(resolve(&mappings, &folders, Role::Archive), None);
}
