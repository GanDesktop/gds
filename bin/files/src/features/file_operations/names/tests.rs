use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
};

use super::{free_name_in_memory, numbered};

#[test]
fn numbered_handles_standard_compound_and_dotfile_names() {
    let cases = [
        ("report.pdf", "report (2).pdf"),
        ("docs", "docs (2)"),
        (".env", ".env (2)"),
        ("..name", "..name (2)"),
        ("archive.tar.gz", "archive (2).tar.gz"),
        ("backup.TAR.ZST", "backup (2).TAR.ZST"),
        ("release-v1.2.3.tar.xz", "release-v1.2.3 (2).tar.xz"),
        ("bundle.tar.bz2", "bundle (2).tar.bz2"),
        ("plain.tar", "plain (2).tar"),
        (".tar.gz", ".tar.gz (2)"),
        (".hidden.tar.gz", ".hidden (2).tar.gz"),
        ("notes.final.txt", "notes.final (2).txt"),
    ];
    for (input, expected) in cases {
        assert_eq!(
            numbered(OsStr::new(input), 2),
            OsString::from(expected),
            "unexpected numbered result for {input:?}"
        );
    }
}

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
