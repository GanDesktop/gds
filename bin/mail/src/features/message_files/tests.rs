use super::{Export, Saved};
use std::{fs, sync::Arc};

#[test]
fn export_is_exact_and_requires_confirmation_before_replacement() {
    let dir = tempfile::tempdir().expect("isolated files");
    let path = dir.path().join("unchanged.eml");
    let first = Export {
        name: "unchanged.eml".into(),
        bytes: Arc::from(&b"Subject: first\r\n\r\n\xff\x00"[..]),
    };
    let second = Export {
        name: first.name.clone(),
        bytes: Arc::from(&b"Subject: next\n\n\x00\x01"[..]),
    };
    assert!(matches!(
        first.write(&path, false).expect("new file"),
        Saved::Written
    ));
    assert!(matches!(
        second.write(&path, false).expect("existing"),
        Saved::Exists
    ));
    assert_eq!(fs::read(&path).expect("initial content"), &*first.bytes);
    assert!(matches!(
        second.write(&path, true).expect("confirmed"),
        Saved::Written
    ));
    assert_eq!(fs::read(&path).expect("replaced"), &*second.bytes);
}

#[test]
fn a_viewer_reuses_exact_copies_and_preserves_an_edit() {
    let cache = tempfile::tempdir().expect("preview cache");
    let part = Export {
        name: "part.pdf".into(),
        bytes: Arc::from(&b"original"[..]),
    };
    let original = part.viewer_copy(cache.path()).expect("initial open");
    assert_eq!(part.viewer_copy(cache.path()).expect("reopen"), original);
    fs::write(&original, b"annotation").expect("external editor");
    let reopened = part
        .viewer_copy(cache.path())
        .expect("pristine second copy");
    assert_ne!(reopened, original);
    assert_eq!(fs::read(original).expect("edited file"), b"annotation");
    assert_eq!(fs::read(reopened).expect("new file"), &*part.bytes);
}
