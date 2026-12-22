use std::path::PathBuf;

use super::Formats;

#[test]
fn local_file_uri_accepts_local_hostname_and_rejects_foreign_or_parameterized_uris() {
    let host = Some("workstation");

    assert_eq!(
        Formats::local_file_uri_with_host("file:///tmp/a%20b.txt", host).expect("empty host"),
        PathBuf::from("/tmp/a b.txt")
    );
    assert_eq!(
        Formats::local_file_uri_with_host("file://localhost/tmp/a.txt", host).expect("localhost"),
        PathBuf::from("/tmp/a.txt")
    );
    assert_eq!(
        Formats::local_file_uri_with_host("file://LOCALHOST/tmp/a.txt", host)
            .expect("uppercase localhost"),
        PathBuf::from("/tmp/a.txt")
    );
    assert_eq!(
        Formats::local_file_uri_with_host("file://workstation/tmp/a.txt", host)
            .expect("matching local hostname"),
        PathBuf::from("/tmp/a.txt")
    );
    assert_eq!(
        Formats::local_file_uri_with_host("file://WORKSTATION/tmp/a.txt", host)
            .expect("case-insensitive local hostname"),
        PathBuf::from("/tmp/a.txt")
    );

    assert!(Formats::local_file_uri_with_host("file://other-host/tmp/a.txt", host).is_err());
    assert!(Formats::local_file_uri_with_host("file://workstation/tmp/a.txt?q=1", host).is_err());
    assert!(Formats::local_file_uri_with_host("file://workstation/tmp/a.txt#frag", host).is_err());
    assert!(Formats::local_file_uri_with_host("file://user@workstation/tmp/a.txt", host).is_err());
    assert!(Formats::local_file_uri_with_host("file://workstation:22/tmp/a.txt", host).is_err());
    assert!(Formats::local_file_uri_with_host("file://workstation/tmp/a%00b", host).is_err());
    assert!(Formats::local_file_uri_with_host("file:relative/a.txt", host).is_err());

    assert!(Formats::copyable_uris_with_host(
        &[
            "file://workstation/tmp/a.txt".to_owned(),
            "sftp://example.com/home/user/doc".to_owned(),
            "archive:///tmp/my%20archive.zip!docs/readme.txt".to_owned(),
        ],
        host,
    ));
    assert!(!Formats::copyable_uris_with_host(
        &["file://other-host/tmp/a.txt".to_owned()],
        host,
    ));
}

#[test]
fn archive_uris_round_trip_through_native_clipboard_encoding() {
    use gds::service::archive::{ArchiveAddress, ArchivePath};
    use zgui::platform::ClipboardMimeOffer;

    use crate::shared::lib::clipboard::{Identity, Mode, UriSnapshot, native::NativeClipboard};

    let addresses = vec![
        ArchiveAddress::root("/tmp/my archive!.zip"),
        ArchiveAddress::new(
            "/tmp/中文 #1.tar.zst",
            ArchivePath::parse("dir/子目录/note?v=1%20!.txt").expect("valid archive inner path"),
        ),
    ];
    let uris: Vec<String> = addresses.iter().map(ArchiveAddress::uri).collect();
    let snapshot = UriSnapshot {
        mode: Mode::Copy,
        uris: uris.clone(),
        identity: Identity(Some("gds:test:archive-uri".to_owned())),
    };

    let encoded = NativeClipboard::encode_uris(&snapshot).expect("encode archive URIs");
    assert!(encoded.copyable, "archive URIs must be marked copyable");
    assert_eq!(encoded.snapshot.uris.len(), 2);

    let offer = ClipboardMimeOffer {
        revision: 7,
        offered_mime_types: encoded
            .entries
            .iter()
            .map(|e| e.mime_type.clone())
            .collect(),
        entries: encoded.entries,
    };
    let decoded = NativeClipboard::decode_uris(&offer)
        .expect("decode archive URIs")
        .expect("non-empty offer");
    assert_eq!(decoded.mode, Mode::Copy);
    assert_eq!(decoded.identity, snapshot.identity);

    let reparsed: Vec<ArchiveAddress> = decoded
        .uris
        .iter()
        .map(|raw| ArchiveAddress::parse(raw).expect("reparse archive URI"))
        .collect();
    assert_eq!(reparsed, addresses);
}
