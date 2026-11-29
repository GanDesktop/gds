use std::ffi::{OsStr, OsString};

use super::{NameError, SplitName, numbered, split_name, validate};

#[test]
fn validate_rejects_illegal_leaf_names_and_accepts_literal_spaces() {
    assert_eq!(validate(OsStr::new("")), Err(NameError::Empty));
    assert_eq!(validate(OsStr::new("a/b")), Err(NameError::Separator));
    assert_eq!(validate(OsStr::new(".")), Err(NameError::Reserved));
    assert_eq!(validate(OsStr::new("..")), Err(NameError::Reserved));
    assert_eq!(validate(OsStr::new("a\0b")), Err(NameError::Invalid));
    assert_eq!(validate(OsStr::new(" leading ")), Ok(()));
    assert_eq!(validate(OsStr::new("中文.tar.gz")), Ok(()));
}

#[test]
fn split_name_recognizes_compound_tar_and_preserves_dotfiles() {
    assert_eq!(
        split_name(OsStr::new("archive.tar.gz")),
        Some(SplitName {
            stem: OsStr::new("archive"),
            compound_mid: Some(OsStr::new("tar")),
            extension: OsStr::new("gz"),
        })
    );
    assert_eq!(
        split_name(OsStr::new("report.pdf")),
        Some(SplitName {
            stem: OsStr::new("report"),
            compound_mid: None,
            extension: OsStr::new("pdf"),
        })
    );
    assert_eq!(split_name(OsStr::new(".env")), None);
    assert_eq!(split_name(OsStr::new(".tar.gz")), None);
    assert_eq!(split_name(OsStr::new("..name")), None);
}

#[test]
fn numbered_handles_standard_compound_and_dotfile_names() {
    assert_eq!(
        numbered(OsStr::new("report.pdf"), 2),
        OsString::from("report (2).pdf")
    );
    assert_eq!(numbered(OsStr::new("docs"), 2), OsString::from("docs (2)"));
    assert_eq!(numbered(OsStr::new(".env"), 2), OsString::from(".env (2)"));
    assert_eq!(
        numbered(OsStr::new("..name"), 2),
        OsString::from("..name (2)")
    );
    assert_eq!(
        numbered(OsStr::new("archive.tar.gz"), 2),
        OsString::from("archive (2).tar.gz")
    );
    assert_eq!(
        numbered(OsStr::new("backup.TAR.ZST"), 2),
        OsString::from("backup (2).TAR.ZST")
    );
    assert_eq!(
        numbered(OsStr::new("release-v1.2.3.tar.xz"), 2),
        OsString::from("release-v1.2.3 (2).tar.xz")
    );
    assert_eq!(
        numbered(OsStr::new("bundle.tar.bz2"), 2),
        OsString::from("bundle (2).tar.bz2")
    );
    assert_eq!(
        numbered(OsStr::new("plain.tar"), 2),
        OsString::from("plain (2).tar")
    );
    assert_eq!(
        numbered(OsStr::new(".tar.gz"), 2),
        OsString::from(".tar.gz (2)")
    );
    assert_eq!(
        numbered(OsStr::new(".hidden.tar.gz"), 2),
        OsString::from(".hidden (2).tar.gz")
    );
    assert_eq!(
        numbered(OsStr::new("notes.final.txt"), 2),
        OsString::from("notes.final (2).txt")
    );
}
