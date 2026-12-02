use std::{fs, io::ErrorKind};

use super::{SymlinkPolicy, open, read_bounded, read_prefix};

#[test]
fn reads_regular_file_and_enforces_size_limit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("sample.txt");
    fs::write(&path, b"hello world").expect("write fixture");

    let read = read_bounded(&path, 32, SymlinkPolicy::Follow).expect("within bounded limit");
    assert_eq!(read.contents, b"hello world");
    assert_eq!(read.metadata.len(), 11);

    let err = read_bounded(&path, 5, SymlinkPolicy::Follow).expect_err("exceeds bounded limit");
    assert_eq!(err.kind(), ErrorKind::InvalidData);

    let prefix = read_prefix(&path, 5, SymlinkPolicy::Follow).expect("prefix read succeeds");
    assert_eq!(prefix.contents, b"hello");

    let mut opened = open(&path, SymlinkPolicy::Follow).expect("open regular file");
    assert_eq!(
        opened.read_bounded(32).expect("opened bounded read"),
        b"hello world"
    );

    let mut opened_small = open(&path, SymlinkPolicy::Follow).expect("reopen regular file");
    let small_err = opened_small
        .read_bounded(5)
        .expect_err("opened bounded read exceeds limit");
    assert_eq!(small_err.kind(), ErrorKind::InvalidData);
}

#[cfg(unix)]
#[test]
fn rejects_fifo_and_symlink_to_fifo_without_blocking() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().expect("tempdir");
    let fifo = dir.path().join("pipe");
    nix::unistd::mkfifo(
        &fifo,
        nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR,
    )
    .expect("mkfifo");

    let direct_err = open(&fifo, SymlinkPolicy::Follow).expect_err("FIFO must be rejected");
    assert_eq!(direct_err.kind(), ErrorKind::InvalidInput);

    let link = dir.path().join("alias.desktop");
    symlink(&fifo, &link).expect("symlink to FIFO");
    let link_err =
        open(&link, SymlinkPolicy::Follow).expect_err("symlink to FIFO must be rejected");
    assert_eq!(link_err.kind(), ErrorKind::InvalidInput);
}

#[cfg(unix)]
#[test]
fn enforces_symlink_policy_and_rejects_directories() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("real.txt");
    fs::write(&target, b"ok").expect("write target");
    let link = dir.path().join("link.txt");
    symlink(&target, &link).expect("symlink");

    let read = read_bounded(&link, 16, SymlinkPolicy::Follow).expect("follow symlink");
    assert_eq!(read.contents, b"ok");

    let reject_err = open(&link, SymlinkPolicy::Reject).expect_err("reject symlink");
    assert_eq!(reject_err.raw_os_error(), Some(nix::libc::ELOOP));

    let dir_err = open(dir.path(), SymlinkPolicy::Follow).expect_err("reject directory");
    assert_eq!(dir_err.raw_os_error(), Some(nix::libc::EISDIR));
}
