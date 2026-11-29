use std::fs::{self, File};

use super::{MimeDatabase, cache::MAX_MIME_CACHE_BYTES};

/// Build a minimal valid big-endian FreeDesktop `mime.cache` v1.2 containing one alias entry.
fn minimal_alias_cache(alias: &str, canonical: &str) -> Vec<u8> {
    let mut buf = vec![0u8; 40];
    buf[0..2].copy_from_slice(&1u16.to_be_bytes());
    buf[2..4].copy_from_slice(&2u16.to_be_bytes());

    let alias_off = u32::try_from(buf.len()).expect("alias offset fits in u32");
    buf.extend_from_slice(alias.as_bytes());
    buf.push(0);
    let pad_alias = (4 - (buf.len() % 4)) % 4;
    buf.resize(buf.len() + pad_alias, 0);

    let canonical_off = u32::try_from(buf.len()).expect("canonical offset fits in u32");
    buf.extend_from_slice(canonical.as_bytes());
    buf.push(0);
    let pad_canonical = (4 - (buf.len() % 4)) % 4;
    buf.resize(buf.len() + pad_canonical, 0);

    let alias_list_off = u32::try_from(buf.len()).expect("alias list offset fits in u32");
    buf[4..8].copy_from_slice(&alias_list_off.to_be_bytes());
    buf.extend_from_slice(&1u32.to_be_bytes());
    buf.extend_from_slice(&alias_off.to_be_bytes());
    buf.extend_from_slice(&canonical_off.to_be_bytes());
    buf
}

#[test]
fn owned_cache_survives_in_place_truncation_and_follows_symlinks() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mime_dir = dir.path().join("mime");
    fs::create_dir(&mime_dir).expect("create mime dir");

    let backing = dir.path().join("store-mime.cache");
    fs::write(&backing, minimal_alias_cache("text/x-legacy", "text/plain"))
        .expect("write backing mime.cache");

    let cache_path = mime_dir.join("mime.cache");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&backing, &cache_path).expect("symlink mime.cache");
    #[cfg(not(unix))]
    fs::copy(&backing, &cache_path).expect("copy mime.cache");

    let db = MimeDatabase::from_directory(dir.path());
    assert!(db.uses_binary_cache());
    assert_eq!(db.unalias("text/x-legacy").as_ref(), "text/plain");

    // Truncate and unlink the backing file in place: an owned buffer remains valid without SIGBUS.
    File::create(&backing)
        .expect("truncate backing mime.cache")
        .set_len(0)
        .expect("zero backing length");
    fs::remove_file(&backing).expect("remove backing mime.cache");
    assert_eq!(db.unalias("text/x-legacy").as_ref(), "text/plain");
}

#[test]
fn truncated_mime_cache_falls_back_to_text_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mime_dir = dir.path().join("mime");
    fs::create_dir(&mime_dir).expect("create mime dir");
    fs::write(mime_dir.join("mime.cache"), b"short").expect("write truncated cache");
    fs::write(mime_dir.join("aliases"), "text/x-short text/plain\n").expect("write text aliases");

    let db = MimeDatabase::from_directory(dir.path());
    assert!(!db.uses_binary_cache());
    assert_eq!(db.unalias("text/x-short").as_ref(), "text/plain");
}

#[test]
fn oversized_mime_cache_is_rejected_and_falls_back_to_text_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mime_dir = dir.path().join("mime");
    fs::create_dir(&mime_dir).expect("create mime dir");
    File::create(mime_dir.join("mime.cache"))
        .expect("create oversized cache")
        .set_len(MAX_MIME_CACHE_BYTES + 1)
        .expect("set oversized sparse length");
    fs::write(mime_dir.join("aliases"), "text/x-huge text/plain\n").expect("write text aliases");

    let db = MimeDatabase::from_directory(dir.path());
    assert!(!db.uses_binary_cache());
    assert_eq!(db.unalias("text/x-huge").as_ref(), "text/plain");
}
