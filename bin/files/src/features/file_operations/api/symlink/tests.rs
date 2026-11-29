use super::*;
use std::fs;

#[test]
fn candidate_name_preserves_extensions_and_compound_archives() {
    assert_eq!(
        candidate_name(OsStr::new("report.pdf"), "link", 1),
        OsString::from("report (link).pdf")
    );
    assert_eq!(
        candidate_name(OsStr::new("report.pdf"), "link", 2),
        OsString::from("report (link 2).pdf")
    );
    assert_eq!(
        candidate_name(OsStr::new("archive.tar.gz"), "链接", 1),
        OsString::from("archive (链接).tar.gz")
    );
    assert_eq!(
        candidate_name(OsStr::new("docs"), "link", 1),
        OsString::from("docs (link)")
    );
    assert_eq!(
        candidate_name(OsStr::new(".env"), "link", 2),
        OsString::from(".env (link 2)")
    );
}

#[test]
fn execute_creates_non_overwriting_symlinks() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("notes.txt");
    fs::write(&target, b"hello").expect("write target");

    let first = Request {
        target: target.clone(),
        directory: dir.path().to_path_buf(),
        link_suffix: "link".to_owned(),
    }
    .execute()
    .expect("create first symlink");
    assert_eq!(first.path, dir.path().join("notes (link).txt"));
    assert_eq!(fs::read_link(&first.path).expect("read link"), target);
    assert!(first.snapshot.is_some());

    let second = Request {
        target: target.clone(),
        directory: dir.path().to_path_buf(),
        link_suffix: "link".to_owned(),
    }
    .execute()
    .expect("create second symlink");
    assert_eq!(second.path, dir.path().join("notes (link 2).txt"));
    assert_eq!(fs::read_link(&second.path).expect("read link 2"), target);
}
