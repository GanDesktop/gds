use super::*;

#[test]
fn parses_mountinfo_with_optional_fields_and_octal_escapes() {
    let sample = concat!(
        "28 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n",
        "44 28 0:42 / /mnt/Team\\040Share\\011Tab\\012NL\\134Slash rw shared:2 master:1 - cifs //nas/share rw\n",
        "55 28 0:43 / relative/mount rw - tmpfs tmpfs rw\n",
        "malformed line without separator\n",
    );
    let entries = parse_mountinfo(sample.as_bytes());
    assert_eq!(
        entries,
        vec![
            MountEntry {
                mount_point: PathBuf::from("/"),
                fs_type: b"ext4".to_vec(),
            },
            MountEntry {
                mount_point: PathBuf::from("/mnt/Team Share\tTab\nNL\\Slash"),
                fs_type: b"cifs".to_vec(),
            },
        ]
    );
}

#[cfg(unix)]
#[test]
fn preserves_non_utf8_mount_point_bytes() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};

    let mut line = b"45 28 0:44 / /mnt/raw-".to_vec();
    line.push(0xFF);
    line.extend_from_slice(b"\\040dir rw - nfs4 server:/export rw\n");
    let entries = parse_mountinfo(&line);
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].mount_point,
        PathBuf::from(OsString::from_vec(b"/mnt/raw-\xff dir".to_vec()))
    );
    assert_eq!(entries[0].fs_type, b"nfs4");
}
