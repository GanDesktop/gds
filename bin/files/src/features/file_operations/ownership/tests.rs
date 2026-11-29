use std::{fs, os::unix::fs::symlink};

use super::*;

#[test]
fn read_and_save_reject_symlinks_without_modifying_target() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("target.txt");
    let link = dir.path().join("link.txt");
    fs::write(&target, b"hello").expect("write target");
    symlink(&target, &link).expect("create symlink");

    let target_info = read(&target).expect("read target ownership");
    assert!(matches!(read(&link), Err(Error::Symlink)));
    assert!(matches!(
        save(
            &link,
            OwnershipChange {
                uid: Some(target_info.uid),
                gid: Some(target_info.gid),
                expected: None,
            },
        ),
        Err(Error::Symlink)
    ));
}

#[test]
fn save_rejects_symlink_swap_after_load_without_following_link() {
    let dir = tempfile::tempdir().expect("tempdir");
    let original = dir.path().join("doc.txt");
    let external_target = dir.path().join("other.txt");
    fs::write(&original, b"v1").expect("write original");
    fs::write(&external_target, b"sensitive").expect("write external target");

    let loaded = read(&original).expect("load original ownership");
    fs::remove_file(&original).expect("remove original");
    symlink(&external_target, &original).expect("replace original with symlink");

    let err = save(
        &original,
        OwnershipChange {
            uid: Some(loaded.uid),
            gid: Some(loaded.gid),
            expected: Some(loaded.identity),
        },
    )
    .expect_err("symlink replacement must be rejected");
    assert!(matches!(err, Error::Symlink));
}

#[test]
fn save_rejects_path_replaced_by_different_regular_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("item.txt");
    let replacement = dir.path().join("replacement.txt");
    fs::write(&path, b"first").expect("write first");
    let loaded = read(&path).expect("load first ownership");

    fs::write(&replacement, b"second").expect("write replacement");
    fs::rename(&replacement, &path).expect("swap file with new inode");

    let err = save(
        &path,
        OwnershipChange {
            uid: Some(loaded.uid),
            gid: Some(loaded.gid),
            expected: Some(loaded.identity),
        },
    )
    .expect_err("replaced inode must be rejected");
    assert!(matches!(err, Error::IdentityChanged));
}

#[test]
fn save_succeeds_for_unchanged_regular_file_identity() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("same.txt");
    fs::write(&path, b"stable").expect("write file");
    let loaded = read(&path).expect("load ownership");

    save(
        &path,
        OwnershipChange {
            uid: Some(loaded.uid),
            gid: Some(loaded.gid),
            expected: Some(loaded.identity),
        },
    )
    .expect("no-op ownership update for matching identity must succeed");
}
