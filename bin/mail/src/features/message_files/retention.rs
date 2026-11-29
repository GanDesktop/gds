//! Retire unmodified viewer copies after 7 days. Files edited in another application remain.
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::Path,
    time::{Duration, SystemTime},
};
const RETAIN: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub(super) fn sweep(root: &Path, now: SystemTime) {
    let Ok(groups) = fs::read_dir(root) else {
        return;
    };
    for group in groups.flatten() {
        let name = group.file_name();
        let Some(hash) = name
            .to_str()
            .filter(|n| n.len() == 64 && n.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            continue;
        };
        if group.file_type().is_ok_and(|ty| ty.is_dir()) {
            clean(&group.path(), hash, now, true);
        }
    }
}

fn clean(directory: &Path, hash: &str, now: SystemTime, subdirs: bool) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for e in entries.flatten() {
        let Ok(ty) = e.file_type() else { continue };
        if ty.is_dir() && subdirs {
            clean(&e.path(), hash, now, false);
            continue;
        }
        if !ty.is_file() {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        if meta.len() > crate::entities::message::mime::MAX_DOCUMENT as u64
            || !meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .is_some_and(|age| age >= RETAIN)
        {
            continue;
        }
        let Ok(file) = fs::File::open(e.path()) else {
            continue;
        };
        let mut digest = Sha256::new();
        if io::copy(
            &mut file.take(crate::entities::message::mime::MAX_DOCUMENT as u64 + 1),
            &mut digest,
        )
        .is_ok()
            && format!("{:x}", digest.finalize()) == hash
        {
            let _ = fs::remove_file(e.path());
        }
    }
    let _ = fs::remove_dir(directory);
}
