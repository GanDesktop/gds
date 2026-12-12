use super::*;

#[cfg(unix)]
#[test]
fn non_utf8_unix_path_round_trips_through_file_uri() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};

    let raw = PathBuf::from(OsString::from_vec(b"/tmp/raw-\xff-name.bin".to_vec()));
    let uri = encode_local_file_uri(&raw);
    assert_eq!(uri, "file:///tmp/raw-%FF-name.bin");
    assert_eq!(parse_local_file_uri(&uri), Some(raw.clone()));
    assert_eq!(
        parse_local_file_uri_with_host(
            "file://workstation/tmp/raw-%FF-name.bin",
            Some("Workstation"),
        ),
        Some(raw),
    );
}

#[test]
fn parse_local_file_uri_matches_rfc8089_local_hosts_only() {
    assert_eq!(
        parse_local_file_uri_with_host("file:///tmp/doc.txt", Some("workstation")),
        Some(PathBuf::from("/tmp/doc.txt"))
    );
    assert_eq!(
        parse_local_file_uri_with_host("file://localhost/tmp/doc.txt", Some("workstation")),
        Some(PathBuf::from("/tmp/doc.txt"))
    );
    assert_eq!(
        parse_local_file_uri_with_host("file://LOCALHOST/tmp/doc.txt", None),
        Some(PathBuf::from("/tmp/doc.txt"))
    );
    assert_eq!(
        parse_local_file_uri_with_host("file://workstation/tmp/doc.txt", Some("workstation")),
        Some(PathBuf::from("/tmp/doc.txt"))
    );
    assert_eq!(
        parse_local_file_uri_with_host("file://WORKSTATION/tmp/doc.txt", Some("workstation")),
        Some(PathBuf::from("/tmp/doc.txt"))
    );
    assert_eq!(
        parse_local_file_uri_with_host("file://other-host/tmp/doc.txt", Some("workstation")),
        None
    );
    assert_eq!(
        parse_local_file_uri_with_host("file://user@workstation/tmp/doc.txt", Some("workstation")),
        None
    );
    assert_eq!(
        parse_local_file_uri_with_host("file://workstation:8080/tmp/doc.txt", Some("workstation")),
        None
    );
    assert_eq!(
        parse_local_file_uri_with_host("file://workstation/tmp/bad%00name", Some("workstation")),
        None
    );
    assert_eq!(
        parse_local_file_uri_with_host("smb://workstation/share", Some("workstation")),
        None
    );
    assert!(is_local_file_host_with("", Some("workstation")));
    assert!(is_local_file_host_with("LocalHost", None));
    assert!(is_local_file_host_with("WorkStation", Some("workstation")));
    assert!(!is_local_file_host_with("other-host", Some("workstation")));

    assert_eq!(
        parse_strict_local_file_url_with_host(
            "file://WORKSTATION/tmp/doc.txt",
            Some("workstation")
        ),
        Some(PathBuf::from("/tmp/doc.txt"))
    );
    assert_eq!(
        parse_strict_local_file_url_with_host("file://other-host/tmp/doc.txt", Some("workstation")),
        None
    );
    assert_eq!(
        parse_strict_local_file_url_with_host(
            "file://workstation/tmp/doc.txt?q=1",
            Some("workstation")
        ),
        None
    );
    assert_eq!(
        parse_strict_local_file_url_with_host(
            "file://workstation/tmp/doc.txt#frag",
            Some("workstation")
        ),
        None
    );
    assert_eq!(
        parse_strict_local_file_url_with_host("file:relative/doc.txt", Some("workstation")),
        None
    );
    assert_eq!(
        parse_strict_local_file_url_with_host(
            "file://user:pass@localhost/tmp/doc.txt",
            Some("workstation")
        ),
        None
    );
    assert_eq!(
        parse_strict_local_file_url_with_host("https://example.com/doc.txt", Some("workstation")),
        None
    );
}

#[test]
fn parse_uri_list_and_gnome_copied_files_handle_comments_crlf_and_actions() {
    let list = "# comment\r\n\r\nfile:///tmp/one.png\r\n  file://workstation/tmp/two%20img.jpg  \nfile://remote/tmp/skip.png\n";
    assert_eq!(
        parse_uri_list(list),
        vec![
            "file:///tmp/one.png",
            "file://workstation/tmp/two%20img.jpg",
            "file://remote/tmp/skip.png",
        ]
    );
    assert_eq!(
        parse_local_uri_list_with_host(list, Some("workstation")),
        vec![
            PathBuf::from("/tmp/one.png"),
            PathBuf::from("/tmp/two img.jpg"),
        ]
    );

    assert_eq!(
        parse_gnome_copied_files("copy\r\nfile:///tmp/a.txt\n# ignored\nfile:///tmp/b.txt\n"),
        Some((
            GnomeCopiedAction::Copy,
            vec!["file:///tmp/a.txt", "file:///tmp/b.txt"]
        ))
    );
    assert_eq!(
        parse_gnome_copied_files("cut\nfile:///tmp/a.txt"),
        Some((GnomeCopiedAction::Cut, vec!["file:///tmp/a.txt"]))
    );
    assert_eq!(parse_gnome_copied_files("copy"), None);
    assert_eq!(parse_gnome_copied_files("move\nfile:///tmp/a.txt"), None);
}
