use super::{RenameError, rename};

#[test]
fn rename_validates_names_detects_unchanged_and_prevents_overwrite() {
    let dir = tempfile::tempdir().expect("temp dir");
    let original = dir.path().join("photo.png");
    let existing = dir.path().join("other.png");
    std::fs::write(&original, b"one").expect("write original");
    std::fs::write(&existing, b"two").expect("write existing");

    assert!(matches!(
        rename(&original, ""),
        Err(RenameError::InvalidName)
    ));
    assert!(matches!(
        rename(&original, "   "),
        Err(RenameError::InvalidName)
    ));
    assert!(matches!(
        rename(&original, "."),
        Err(RenameError::InvalidName)
    ));
    assert!(matches!(
        rename(&original, ".."),
        Err(RenameError::InvalidName)
    ));
    assert!(matches!(
        rename(&original, "sub/name.png"),
        Err(RenameError::InvalidName)
    ));
    assert!(matches!(
        rename(&original, "sub\\name.png"),
        Err(RenameError::InvalidName)
    ));
    assert!(matches!(
        rename(&original, "a\0b.png"),
        Err(RenameError::InvalidName)
    ));

    assert_eq!(
        rename(&original, "photo.png").expect("unchanged rename"),
        None
    );

    assert!(matches!(
        rename(&original, "other.png"),
        Err(RenameError::AlreadyExists(name)) if name == "other.png"
    ));
    assert_eq!(std::fs::read(&existing).expect("read existing"), b"two");

    // Leading/trailing whitespace is preserved verbatim rather than silently trimmed.
    let spaced = rename(&original, "  renamed.png  ")
        .expect("valid rename with spaces")
        .expect("should return new path");
    assert_eq!(spaced, dir.path().join("  renamed.png  "));
    assert!(!original.exists());
    assert_eq!(std::fs::read(&spaced).expect("read renamed"), b"one");

    let plain = rename(&spaced, "renamed.png")
        .expect("rename to plain name")
        .expect("should return plain path");
    assert_eq!(plain, dir.path().join("renamed.png"));
    assert!(!spaced.exists());
    assert_eq!(std::fs::read(&plain).expect("read plain"), b"one");
}
