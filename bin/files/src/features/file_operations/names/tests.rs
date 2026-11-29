use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
};

use super::free_name_in_memory;

#[test]
fn free_name_in_memory_skips_reserved_names_without_touching_disk() {
    let reserved: HashSet<OsString> = [
        OsString::from("New Folder"),
        OsString::from("New Folder (2)"),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        free_name_in_memory(OsStr::new("New Folder"), &reserved).expect("free name"),
        OsString::from("New Folder (3)")
    );
    assert_eq!(
        free_name_in_memory(OsStr::new("Docs"), &reserved).expect("unused name"),
        OsString::from("Docs")
    );
}
