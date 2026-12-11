use super::*;

fn folder(name: &str, delimiter: Option<&str>, selectable: bool, flag: &str) -> Folder {
    Folder {
        name: name.to_owned(),
        delimiter: delimiter.map(str::to_owned),
        selectable,
        subscribed: None,
        flags: vec![flag.to_owned()],
        gmail_all_mail: false,
    }
}

#[test]
fn catalog_preserves_protocol_paths_and_groups_only_advertised_parents() {
    let catalog = [
        folder("Projects.2026.Work", Some("."), true, ""),
        folder("Projects", Some("."), false, ""),
        folder("literal/slash", None, true, ""),
        folder("Inbox", Some("/"), true, ""),
        folder("Inbox/Receipts", Some("/"), true, ""),
        folder("Projects.Done", Some("."), true, "\\Sent"),
    ];
    let rows = catalog_rows(&catalog, "Inbox label");
    let paths: Vec<_> = rows.iter().map(|row| row.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "INBOX",
            "Inbox/Receipts",
            "Projects",
            "Projects.2026.Work",
            "Projects.Done",
            "literal/slash"
        ]
    );
    assert_eq!(rows[0].label, "Inbox label");
    assert!(rows[0].branch && rows[0].selectable);
    assert_eq!(rows[1].parents, ["INBOX"]);
    assert!(rows[2].branch && !rows[2].selectable);
    assert_eq!(rows[3].parents, ["Projects"]);
    assert_eq!(rows[3].label, "2026.Work");
    assert_eq!(rows[4].icon, IconName::Send);
    assert!(rows[5].parents.is_empty());
    assert_eq!(rows[5].label, "literal/slash");
}

#[test]
fn inbox_is_available_before_discovery() {
    let rows = catalog_rows(&[], "Inbox");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "INBOX");
    assert!(rows[0].selectable);
}
