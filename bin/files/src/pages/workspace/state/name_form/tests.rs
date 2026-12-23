use std::ffi::OsString;

use super::{NameForm, NamePurpose};

#[test]
fn purpose_icons_labels_and_rename_validation_match_gpui_parity() {
    let new_folder = NameForm::new(
        NamePurpose::NewFolder,
        "New Folder".into(),
        OsString::from("New Folder"),
    );
    assert_eq!(new_folder.confirm_key(), "new-folder-confirm");
    assert_eq!(new_folder.cancel_key(), "operation-cancel");
    assert!(new_folder.checked_name("New Folder").is_ok());

    let rename_form = NameForm::new(
        NamePurpose::Rename,
        "Rename".into(),
        OsString::from("report.txt"),
    );
    assert_eq!(rename_form.confirm_key(), "rename-confirm");
    assert_eq!(rename_form.cancel_key(), "operation-cancel");
    assert_eq!(rename_form.selection_end, "report".len());
    assert_eq!(
        rename_form.checked_name("report.txt"),
        Err("rename-error-unchanged")
    );
    assert_eq!(
        rename_form.checked_name("summary.txt"),
        Ok(OsString::from("summary.txt"))
    );

    let archive_form = NameForm::new(
        NamePurpose::Rename,
        "Rename".into(),
        OsString::from("backup.tar.gz"),
    );
    assert_eq!(archive_form.selection_end, "backup".len());
}
