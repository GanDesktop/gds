use super::*;

#[test]
fn parses_sorts_filters_private_and_preserves_raw_unix_bytes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let xbel = dir.path().join("recently-used.xbel");
    let sample = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0"
      xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks"
      xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info">
  <bookmark href="file:///tmp/older.txt" added="2026-11-20T10:00:00Z" modified="2026-11-20T10:00:00Z" visited="2026-11-20T10:00:00Z">
    <info>
      <metadata owner="http://freedesktop.org">
        <mime:mime-type type="text/plain"/>
      </metadata>
    </info>
  </bookmark>
  <bookmark href="file:///tmp/secret.txt" added="2026-11-24T12:00:00Z" modified="2026-11-24T12:00:00Z" visited="2026-11-24T12:00:00Z">
    <info>
      <metadata owner="http://freedesktop.org">
        <mime:mime-type type="text/plain"/>
        <bookmark:private/>
      </metadata>
    </info>
  </bookmark>
  <bookmark href="https://example.org/ignored" added="2026-11-24T13:00:00Z" modified="2026-11-24T13:00:00Z" visited="2026-11-24T13:00:00Z"/>
  <bookmark href="file:///tmp/report%20%231.pdf" added="2026-11-24T10:00:00Z" modified="2026-11-24T11:00:00Z" visited="2026-11-24T11:30:00Z">
    <info>
      <metadata owner="http://freedesktop.org">
        <mime:mime-type type="application/pdf"/>
      </metadata>
    </info>
  </bookmark>
</xbel>
"#;
    fs::write(&xbel, sample).expect("write sample xbel");

    let entries = read_from(&xbel).expect("read entries");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].path, PathBuf::from("/tmp/report #1.pdf"));
    assert_eq!(entries[0].mime_type.as_deref(), Some("application/pdf"));
    assert_eq!(entries[1].path, PathBuf::from("/tmp/older.txt"));
}

#[test]
fn record_updates_entry_losslessly_preserving_foreign_apps_groups_and_private_items() {
    let dir = tempfile::tempdir().expect("tempdir");
    let xbel = dir.path().join("recently-used.xbel");
    let sample = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0"
      xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks"
      xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info">
  <bookmark href="file:///tmp/doc.md" added="2026-11-20T09:00:00Z" modified="2026-11-20T09:00:00Z" visited="2026-11-20T09:00:00Z">
    <info>
      <metadata owner="http://freedesktop.org">
        <mime:mime-type type="text/markdown"/>
        <bookmark:groups>
          <bookmark:group>Editors</bookmark:group>
        </bookmark:groups>
        <bookmark:applications>
          <bookmark:application name="Firefox" exec="&apos;firefox&apos; %u" modified="2026-11-20T09:00:00Z" count="3"/>
        </bookmark:applications>
      </metadata>
    </info>
  </bookmark>
  <bookmark href="file:///tmp/private.key" added="2026-11-21T09:00:00Z" modified="2026-11-21T09:00:00Z" visited="2026-11-21T09:00:00Z">
    <info>
      <metadata owner="http://freedesktop.org">
        <bookmark:private/>
      </metadata>
    </info>
  </bookmark>
</xbel>
"#;
    fs::write(&xbel, sample).expect("write initial xbel");

    record_at_timestamp(
        &xbel,
        Path::new("/tmp/doc.md"),
        Some("text/markdown"),
        "GDS Files",
        "'gds-files' %u",
        "2026-11-24T12:00:00Z",
    )
    .expect("record existing doc");
    record_at_timestamp(
        &xbel,
        Path::new("/tmp/doc.md"),
        Some("text/markdown"),
        "GDS Files",
        "'gds-files' %u",
        "2026-11-24T12:05:00Z",
    )
    .expect("increment count");
    record_at_timestamp(
        &xbel,
        Path::new("/tmp/brand new.png"),
        Some("image/png"),
        "GDS Files",
        "'gds-files' %u",
        "2026-11-24T12:10:00Z",
    )
    .expect("record new file");

    let raw = fs::read_to_string(&xbel).expect("read updated xbel");
    assert!(raw.contains("<bookmark:group>Editors</bookmark:group>"));
    assert!(raw.contains("name=\"Firefox\""));
    assert!(raw.contains("count=\"2\""));
    assert!(raw.contains("file:///tmp/private.key"));
    assert!(raw.contains("added=\"2026-11-20T09:00:00Z\""));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(&xbel).expect("xbel meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let entries = read_from(&xbel).expect("read back");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].path, PathBuf::from("/tmp/brand new.png"));
    assert_eq!(entries[1].path, PathBuf::from("/tmp/doc.md"));

    remove_at(&xbel, Path::new("/tmp/doc.md")).expect("remove doc.md");
    let after_remove = read_from(&xbel).expect("read after remove");
    assert_eq!(after_remove.len(), 1);
    assert_eq!(after_remove[0].path, PathBuf::from("/tmp/brand new.png"));

    clear_at(&xbel).expect("clear xbel");
    assert!(read_from(&xbel).expect("empty after clear").is_empty());
    let after_clear = fs::read_to_string(&xbel).expect("read after clear");
    assert!(
        after_clear.contains("file:///tmp/private.key"),
        "clear_at must preserve private bookmarks"
    );
}

#[test]
fn recording_at_capacity_evicts_the_oldest_shared_bookmark_only_when_adding_a_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let xbel = dir.path().join("recently-used.xbel");
    let local: String = (0..998)
        .map(|i| format!(r#"<bookmark href="file:///tmp/{i}" added="2001-01-01T00:00:00Z"/>"#))
        .collect();
    let oldest = r#"<bookmark href="https://example.org/old" modified="2000-01-01T00:00:00Z"/>"#;
    let retained = r#"<bookmark href="https://example.org/keep" added="1999-01-01T00:00:00Z" visited="2002-01-01T00:00:00Z"><info><metadata owner="other-app"><label>keep</label></metadata></info></bookmark>"#;
    fs::write(
        &xbel,
        format!(r#"<xbel version="1.0">{local}{oldest}{retained}</xbel>"#),
    )
    .expect("seed 1,000 bookmarks");

    record_at(&xbel, Path::new("/tmp/0"), None, "Files", "gds-files %u").expect("reopen file");
    assert!(
        fs::read_to_string(&xbel)
            .expect("updated history")
            .contains(oldest)
    );

    record_at(&xbel, Path::new("/tmp/new"), None, "Files", "gds-files %u").expect("add file");
    let raw = fs::read_to_string(&xbel).expect("read history");
    let doc = Document::parse(&raw).expect("parse history");
    assert_eq!(
        doc.root_element()
            .children()
            .filter(|n| n.has_tag_name("bookmark"))
            .count(),
        1_000
    );
    assert!(!raw.contains("https://example.org/old"));
    assert!(raw.contains(retained));
    assert!(raw.contains("file:///tmp/new"));
}

#[test]
fn record_and_clear_refuse_malformed_or_wrong_root_xbel_without_overwriting() {
    let dir = tempfile::tempdir().expect("tempdir");

    let malformed_path = dir.path().join("malformed.xbel");
    let malformed = "<xbel><bookmark href=\"file:///tmp/keep.txt\"";
    fs::write(&malformed_path, malformed).expect("write malformed xbel");

    let record_err = record_at_timestamp(
        &malformed_path,
        Path::new("/tmp/new.txt"),
        Some("text/plain"),
        "GDS Files",
        "'gds-files' %u",
        "2026-11-24T12:00:00Z",
    )
    .expect_err("record must reject malformed XBEL");
    assert_eq!(record_err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read_to_string(&malformed_path).expect("read malformed after record"),
        malformed,
        "malformed XBEL must stay intact on disk"
    );

    let clear_err = clear_at(&malformed_path).expect_err("clear must reject malformed XBEL");
    assert_eq!(clear_err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read_to_string(&malformed_path).expect("read malformed after clear"),
        malformed
    );

    let wrong_root_path = dir.path().join("wrong-root.xbel");
    let wrong_root = "<?xml version=\"1.0\"?><bookmarks><item/></bookmarks>\n";
    fs::write(&wrong_root_path, wrong_root).expect("write wrong root");

    let record_root_err = record_at_timestamp(
        &wrong_root_path,
        Path::new("/tmp/new.txt"),
        Some("text/plain"),
        "GDS Files",
        "'gds-files' %u",
        "2026-11-24T12:00:00Z",
    )
    .expect_err("record must reject non-xbel root");
    assert_eq!(record_root_err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read_to_string(&wrong_root_path).expect("read wrong root after record"),
        wrong_root
    );

    let clear_root_err = clear_at(&wrong_root_path).expect_err("clear must reject non-xbel root");
    assert_eq!(clear_root_err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read_to_string(&wrong_root_path).expect("read wrong root after clear"),
        wrong_root
    );
}

#[test]
fn update_preserves_scoped_bookmark_namespaces_and_avoids_fallback_prefix_collisions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let xbel = dir.path().join("scoped.xbel");
    let sample = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0"
      xmlns:bookmark="https://foreign.example/bookmark"
      xmlns:gdsbookmark="https://foreign.example/gdsbookmark"
      xmlns:mime="https://foreign.example/mime"
      xmlns:gdsmime="https://foreign.example/gdsmime">
  <bookmark href="file:///tmp/scoped.txt"
            xmlns:custom="https://example.org/scoped"
            custom:origin="desktop"
            added="2026-11-20T09:00:00Z"
            modified="2026-11-20T09:00:00Z"
            visited="2026-11-20T09:00:00Z">
    <info>
      <metadata owner="https://example.org/scoped">
        <custom:note>preserve me</custom:note>
      </metadata>
    </info>
  </bookmark>
</xbel>
"#;
    fs::write(&xbel, sample).expect("write scoped fixture");

    record_at_timestamp(
        &xbel,
        Path::new("/tmp/scoped.txt"),
        Some("text/plain"),
        "GDS Files",
        "'gds-files' %u",
        "2026-11-24T12:00:00Z",
    )
    .expect("record scoped bookmark");

    let raw = fs::read_to_string(&xbel).expect("read updated xbel");
    let doc = Document::parse(&raw).expect("updated XML with scoped namespaces must parse cleanly");
    assert!(
        raw.contains(
            "xmlns:gdsbookmark2=\"http://www.freedesktop.org/standards/desktop-bookmarks\""
        )
    );
    assert!(
        raw.contains("xmlns:gdsmime2=\"http://www.freedesktop.org/standards/shared-mime-info\"")
    );
    assert!(raw.contains("xmlns:custom=\"https://example.org/scoped\""));
    assert!(raw.contains("custom:origin=\"desktop\""));
    assert!(raw.contains("<custom:note>preserve me</custom:note>"));

    let app_found = doc.descendants().any(|node| {
        node.is_element()
            && node.tag_name().name() == "application"
            && node.tag_name().namespace() == Some(BOOKMARK_NS)
            && node.attribute("name") == Some("GDS Files")
    });
    assert!(
        app_found,
        "application node must use the desktop-bookmarks namespace"
    );

    let entries = read_from(&xbel).expect("round-trip read");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, PathBuf::from("/tmp/scoped.txt"));
    assert_eq!(entries[0].mime_type.as_deref(), Some("text/plain"));
}

#[test]
fn update_handles_shadowed_bookmark_prefix_on_bookmark_element() {
    let dir = tempfile::tempdir().expect("tempdir");
    let xbel = dir.path().join("shadowed.xbel");
    let sample = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0"
      xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks"
      xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info">
  <bookmark href="file:///tmp/shadowed.txt"
            xmlns:bookmark="https://foreign.example/shadow"
            bookmark:flag="1"
            added="2026-11-20T09:00:00Z"
            modified="2026-11-20T09:00:00Z"
            visited="2026-11-20T09:00:00Z"/>
</xbel>
"#;
    fs::write(&xbel, sample).expect("write shadowed fixture");

    record_at_timestamp(
        &xbel,
        Path::new("/tmp/shadowed.txt"),
        Some("text/plain"),
        "GDS Files",
        "'gds-files' %u",
        "2026-11-24T12:00:00Z",
    )
    .expect("record shadowed bookmark");

    let raw = fs::read_to_string(&xbel).expect("read updated shadowed xbel");
    let doc = Document::parse(&raw).expect("updated shadowed XML must parse cleanly");
    let has_app = doc.descendants().any(|node| {
        node.is_element()
            && node.tag_name().name() == "application"
            && node.tag_name().namespace() == Some(BOOKMARK_NS)
            && node.attribute("name") == Some("GDS Files")
    });
    assert!(
        has_app,
        "inserted application element must still belong to BOOKMARK_NS despite shadowing"
    );
}

#[cfg(unix)]
#[test]
fn read_and_record_reject_fifo_without_blocking() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fifo = dir.path().join("recently-used.xbel");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).expect("create fifo");

    assert!(read_from(&fifo).is_err());
    assert!(
        record_at_timestamp(
            &fifo,
            Path::new("/tmp/doc.txt"),
            Some("text/plain"),
            "GDS Files",
            "'gds-files' %u",
            "2026-11-24T12:00:00Z",
        )
        .is_err()
    );
}

#[test]
fn updates_self_closing_and_incomplete_bookmarks_preserving_foreign_namespaces_and_nodes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let xbel = dir.path().join("recently-used.xbel");
    let sample = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0"
      xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks"
      xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info"
      xmlns:custom="https://example.org/custom">
  <title>Desktop Recent Files</title>
  <bookmark href="file:///tmp/self-closing.txt" added="2026-11-20T09:00:00Z" modified="2026-11-20T09:00:00Z" visited="2026-11-20T09:00:00Z"/>
  <bookmark href="file:///tmp/no-apps.txt" added="2026-11-20T10:00:00Z" modified="2026-11-20T10:00:00Z" visited="2026-11-20T10:00:00Z">
    <info>
      <metadata owner="http://freedesktop.org">
        <mime:mime-type type="text/plain"/>
      </metadata>
    </info>
  </bookmark>
  <bookmark href="file:///tmp/empty-apps.txt" added="2026-11-20T11:00:00Z" modified="2026-11-20T11:00:00Z" visited="2026-11-20T11:00:00Z">
    <info>
      <metadata owner="http://freedesktop.org">
        <bookmark:groups><bookmark:group>Work</bookmark:group></bookmark:groups>
        <bookmark:applications/>
      </metadata>
    </info>
  </bookmark>
  <bookmark href="https://example.org/remote" added="2026-11-20T12:00:00Z" modified="2026-11-20T12:00:00Z" visited="2026-11-20T12:00:00Z">
    <info>
      <metadata owner="https://example.org/custom">
        <custom:tag>keep</custom:tag>
      </metadata>
    </info>
  </bookmark>
  <bookmark href="file:///tmp/secret.key" added="2026-11-20T13:00:00Z" modified="2026-11-20T13:00:00Z" visited="2026-11-20T13:00:00Z">
    <info>
      <metadata owner="http://freedesktop.org">
        <bookmark:private/>
      </metadata>
    </info>
  </bookmark>
</xbel>
"#;
    fs::write(&xbel, sample).expect("write fixture");

    for (file, mime, ts) in [
        (
            "/tmp/self-closing.txt",
            "text/plain",
            "2026-11-24T12:00:00Z",
        ),
        ("/tmp/no-apps.txt", "text/plain", "2026-11-24T12:01:00Z"),
        ("/tmp/empty-apps.txt", "text/plain", "2026-11-24T12:02:00Z"),
    ] {
        record_at_timestamp(
            &xbel,
            Path::new(file),
            Some(mime),
            "GDS Files",
            "'gds-files' %u",
            ts,
        )
        .expect("record bookmark");
    }

    let raw = fs::read_to_string(&xbel).expect("read updated xbel");
    let doc = Document::parse(&raw).expect("updated XML must remain well-formed");
    assert!(raw.contains("xmlns:custom=\"https://example.org/custom\""));
    assert!(raw.contains("<title>Desktop Recent Files</title>"));
    assert!(raw.contains("<custom:tag>keep</custom:tag>"));
    assert!(raw.contains("<bookmark:group>Work</bookmark:group>"));

    let entries = read_from(&xbel).expect("parse visible entries");
    assert_eq!(entries.len(), 3);
    let app_nodes = doc
        .descendants()
        .filter(|node| {
            node.is_element()
                && node.tag_name().name() == "application"
                && node.tag_name().namespace() == Some(BOOKMARK_NS)
                && node.attribute("name") == Some("GDS Files")
        })
        .count();
    assert_eq!(app_nodes, 3);

    clear_at(&xbel).expect("clear visible local entries");
    assert!(
        read_from(&xbel)
            .expect("no visible local entries")
            .is_empty()
    );
    let cleared = fs::read_to_string(&xbel).expect("read cleared xbel");
    Document::parse(&cleared).expect("cleared XML must remain well-formed");
    assert!(cleared.contains("https://example.org/remote"));
    assert!(cleared.contains("file:///tmp/secret.key"));
    assert!(cleared.contains("<title>Desktop Recent Files</title>"));
    assert!(cleared.contains("xmlns:custom=\"https://example.org/custom\""));
}

#[test]
fn write_lock_blocks_when_external_holder_locks_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let xbel = dir.path().join("recently-used.xbel");
    let lock_file = open_lock_file(&lock_file_path(&xbel)).expect("open lock file");
    lock_file.try_lock().expect("acquire external lock");

    let blocked = acquire_write_lock_with_budget(&xbel, Duration::ZERO);
    assert!(
        matches!(blocked, Err(ref err) if err.kind() == io::ErrorKind::WouldBlock),
        "write lock must fail with WouldBlock while another holder owns the flock"
    );

    drop(lock_file);
    record_at_timestamp(
        &xbel,
        Path::new("/tmp/locked.txt"),
        Some("text/plain"),
        "GDS Files",
        "'gds-files' %u",
        "2026-11-24T12:00:00Z",
    )
    .expect("writer completes once lock releases");

    let entries = read_from(&xbel).expect("read written entry");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, PathBuf::from("/tmp/locked.txt"));
}

#[cfg(unix)]
#[test]
fn non_utf8_unix_path_round_trips_through_file_uri() {
    use std::os::unix::ffi::OsStringExt as _;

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
fn a_hostname_change_applies_to_the_next_bookmark_batch() {
    let xml = r#"<xbel>
        <bookmark href="file://old-machine/tmp/before"/>
        <bookmark href="file://new-machine/tmp/after"/>
        <bookmark href="file://localhost/tmp/shared"/>
    </xbel>"#;
    let paths = |hostname| {
        parse_entries(xml, Some(hostname))
            .unwrap()
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        paths("old-machine"),
        [Path::new("/tmp/before"), Path::new("/tmp/shared")]
    );
    assert_eq!(
        paths("new-machine"),
        [Path::new("/tmp/after"), Path::new("/tmp/shared")]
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
}
