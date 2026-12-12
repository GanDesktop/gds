use super::*;
#[test]
fn kde_format_has_no_csv_escaping() {
    assert_eq!(
        decode("工作,, Project/design,\"a,b\"".as_bytes()).unwrap(),
        ["工作", " Project/design", "\"a", "b\""]
    );
    assert!(validate("a,b").is_err());
}
#[test]
#[cfg(target_os = "linux")]
fn write_round_trip_and_clear_removes_attribute() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    std::fs::write(&a, "a").unwrap();
    write(&a, &["工作/设计".into(), "keep".into()]).unwrap();
    assert_eq!(read(&a).unwrap(), ["工作/设计", "keep"]);
    write(&a, &[]).unwrap();
    assert!(getxattr_vec(&a, ATTRIBUTE, false).unwrap().is_none());
}
#[test]
#[cfg(target_os = "linux")]
fn editor_delta_retains_unrelated_external_changes() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let original = vec!["old".into(), "keep".into()];
    write(file.path(), &original).unwrap();
    write(
        file.path(),
        &["old".into(), "keep".into(), "external".into()],
    )
    .unwrap();
    apply_edit(file.path(), &original, &["keep".into(), "new".into()]).unwrap();
    assert_eq!(read(file.path()).unwrap(), ["keep", "external", "new"]);
}

#[test]
#[cfg(target_os = "linux")]
fn apply_edit_works_on_directories_and_clears_removed_tags() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("folder");
    std::fs::create_dir(&folder).unwrap();
    let original = vec!["old".into(), "keep".into()];
    write(&folder, &original).unwrap();
    write(&folder, &["old".into(), "keep".into(), "external".into()]).unwrap();
    apply_edit(&folder, &original, &["keep".into(), "new".into()]).unwrap();
    assert_eq!(read(&folder).unwrap(), ["keep", "external", "new"]);

    let current = read(&folder).unwrap();
    apply_edit(&folder, &current, &[]).unwrap();
    assert!(getxattr_vec(&folder, ATTRIBUTE, false).unwrap().is_none());
}

#[test]
#[cfg(target_os = "linux")]
fn apply_edit_rejects_symlinks_and_fifos_without_blocking_or_following() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    std::fs::write(&target, "content").unwrap();
    write(&target, &["preserved".into()]).unwrap();

    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let err = apply_edit(&link, &[], &["injected".into()]).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(read(&target).unwrap(), ["preserved"]);

    let dangling = dir.path().join("dangling");
    std::os::unix::fs::symlink(dir.path().join("missing"), &dangling).unwrap();
    let err = apply_edit(&dangling, &[], &["injected".into()]).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

    let fifo = dir.path().join("fifo");
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .unwrap();
    let err = apply_edit(&fifo, &[], &["injected".into()]).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

    // Direct `write()` shares the same O_NOFOLLOW and regular-file/directory guarantees.
    let err = write(&link, &["injected".into()]).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(read(&target).unwrap(), ["preserved"]);
    let err = write(&dangling, &["injected".into()]).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    let err = write(&fifo, &["injected".into()]).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
}

#[test]
#[cfg(target_os = "linux")]
fn copy_from_writes_files_and_dirs_and_rejects_symlink_or_fifo_destinations() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    std::fs::write(&source, "source").unwrap();
    write(&source, &["work".into(), "urgent".into()]).unwrap();
    let source_file = std::fs::File::open(&source).unwrap();

    let dest_file = dir.path().join("dest_file");
    std::fs::write(&dest_file, "dest").unwrap();
    copy_from(&source_file, &dest_file).unwrap();
    assert_eq!(read(&dest_file).unwrap(), ["work", "urgent"]);

    let dest_dir = dir.path().join("dest_dir");
    std::fs::create_dir(&dest_dir).unwrap();
    copy_from(&source_file, &dest_dir).unwrap();
    assert_eq!(read(&dest_dir).unwrap(), ["work", "urgent"]);

    let target = dir.path().join("target");
    std::fs::write(&target, "target").unwrap();
    write(&target, &["untouched".into()]).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let err = copy_from(&source_file, &link).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(read(&target).unwrap(), ["untouched"]);

    let fifo = dir.path().join("fifo");
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .unwrap();
    let err = copy_from(&source_file, &fifo).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
}

#[test]
#[cfg(target_os = "linux")]
fn copy_from_preserves_portable_user_xattrs_and_reads_origin_and_mime() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("downloaded.bin");
    std::fs::write(&source, b"hello").unwrap();
    write(&source, &["work".into()]).unwrap();
    rustix::fs::setxattr(
        &source,
        ORIGIN_URL_ATTRIBUTE,
        b"https://example.com/files/report.pdf",
        rustix::fs::XattrFlags::empty(),
    )
    .unwrap();
    rustix::fs::setxattr(
        &source,
        MIME_TYPE_ATTRIBUTE,
        b"application/pdf",
        rustix::fs::XattrFlags::empty(),
    )
    .unwrap();
    rustix::fs::setxattr(
        &source,
        "user.xdg.comment",
        b"Quarterly summary",
        rustix::fs::XattrFlags::empty(),
    )
    .unwrap();

    assert_eq!(
        read_extended_metadata(&source).origin_url.as_deref(),
        Some("https://example.com/files/report.pdf")
    );
    assert_eq!(read_mime_type(&source).as_deref(), Some("application/pdf"));

    let dest = dir.path().join("copied.bin");
    std::fs::write(&dest, b"hello").unwrap();
    let source_file = std::fs::File::open(&source).unwrap();
    copy_from(&source_file, &dest).unwrap();

    assert_eq!(read(&dest).unwrap(), ["work"]);
    assert_eq!(
        read_extended_metadata(&dest).origin_url.as_deref(),
        Some("https://example.com/files/report.pdf")
    );
    assert_eq!(read_mime_type(&dest).as_deref(), Some("application/pdf"));
    assert_eq!(
        read_named_raw(&dest, "user.xdg.comment").as_deref(),
        Some(b"Quarterly summary".as_slice())
    );
}

#[cfg(target_os = "linux")]
fn read_named_raw(path: &std::path::Path, name: &str) -> Option<Vec<u8>> {
    let mut bytes = vec![0; 4096];
    let count = rustix::fs::getxattr(path, name, bytes.as_mut_slice()).ok()?;
    bytes.truncate(count);
    Some(bytes)
}

#[test]
#[cfg(target_os = "linux")]
fn comment_round_trip_clears_validates_and_rejects_symlinks_and_fifos() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("doc.txt");
    std::fs::write(&file, b"hello").unwrap();

    assert_eq!(read_comment(&file).unwrap(), None);

    write_comment(&file, Some("  Initial review note  ")).unwrap();
    assert_eq!(
        read_comment(&file).unwrap().as_deref(),
        Some("Initial review note")
    );

    // Clearing with empty or whitespace removes the attribute.
    write_comment(&file, Some("   ")).unwrap();
    assert_eq!(read_comment(&file).unwrap(), None);
    assert!(read_named_raw(&file, COMMENT_ATTRIBUTE).is_none());

    // Validation rejects NUL bytes and oversized payloads.
    let nul_err = write_comment(&file, Some("bad\0note")).unwrap_err();
    assert_eq!(nul_err.kind(), io::ErrorKind::InvalidInput);
    let big = "a".repeat(MAX_COMMENT_BYTES + 1);
    let size_err = write_comment(&file, Some(&big)).unwrap_err();
    assert_eq!(size_err.kind(), io::ErrorKind::InvalidInput);

    // Reject symlinks without following them and FIFOs without blocking.
    let link = dir.path().join("link.txt");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    let link_err = write_comment(&link, Some("via link")).unwrap_err();
    assert_eq!(link_err.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(read_comment(&file).unwrap(), None);

    let fifo = dir.path().join("pipe");
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
    )
    .unwrap();
    let fifo_err = write_comment(&fifo, Some("on fifo")).unwrap_err();
    assert_eq!(fifo_err.kind(), io::ErrorKind::InvalidInput);
}

#[test]
#[cfg(target_os = "linux")]
fn extended_metadata_reads_referrer_email_and_charset_and_filters_invalid_values() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("attachment.txt");
    std::fs::write(&file, b"hello").unwrap();

    assert_eq!(read_extended_metadata(&file), ExtendedMetadata::default());
    assert!(read_extended_metadata(&file).is_empty());

    for (attr, value) in [
        (
            ORIGIN_URL_ATTRIBUTE,
            "https://cdn.example.com/files/doc.txt",
        ),
        (REFERRER_URL_ATTRIBUTE, "https://example.com/downloads"),
        (ORIGIN_EMAIL_FROM_ATTRIBUTE, "Alice <alice@example.com>"),
        (ORIGIN_EMAIL_SUBJECT_ATTRIBUTE, "Q4 Architecture Review"),
        (ORIGIN_EMAIL_MESSAGE_ID_ATTRIBUTE, "<msg-42@example.com>"),
        (CHARSET_ATTRIBUTE, "UTF-8"),
    ] {
        rustix::fs::setxattr(
            &file,
            attr,
            value.as_bytes(),
            rustix::fs::XattrFlags::empty(),
        )
        .unwrap();
    }

    let meta = read_extended_metadata(&file);
    assert_eq!(
        meta,
        ExtendedMetadata {
            origin_url: Some("https://cdn.example.com/files/doc.txt".into()),
            referrer_url: Some("https://example.com/downloads".into()),
            email_from: Some("Alice <alice@example.com>".into()),
            email_subject: Some("Q4 Architecture Review".into()),
            email_message_id: Some("<msg-42@example.com>".into()),
            charset: Some("UTF-8".into()),
        }
    );

    // Control characters and invalid charset strings are ignored rather than surfaced.
    rustix::fs::setxattr(
        &file,
        REFERRER_URL_ATTRIBUTE,
        b"https://bad\nnewline",
        rustix::fs::XattrFlags::empty(),
    )
    .unwrap();
    rustix::fs::setxattr(
        &file,
        CHARSET_ATTRIBUTE,
        b"utf 8 with spaces",
        rustix::fs::XattrFlags::empty(),
    )
    .unwrap();
    let filtered = read_extended_metadata(&file);
    assert_eq!(filtered.referrer_url, None);
    assert_eq!(filtered.charset, None);
}

#[test]
#[cfg(target_os = "linux")]
fn xattr_probes_distinguish_absence_malformed_values_and_io_failures() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("probe.bin");
    std::fs::write(&file, b"data").unwrap();

    let mut buf = vec![0u8; MAX_TEXT_XATTR_BYTES];

    // 1. Genuine absence (ENODATA) reports Absent, not Malformed or Failed.
    assert!(matches!(
        probe_text_xattr(&file, ORIGIN_URL_ATTRIBUTE, &mut buf),
        ProbeOutcome::Absent
    ));
    assert!(matches!(probe_mime_type(&file), ProbeOutcome::Absent));

    // 2. Non-UTF-8 bytes, control characters, bad MIME syntax, and ERANGE report Malformed.
    rustix::fs::setxattr(
        &file,
        ORIGIN_URL_ATTRIBUTE,
        &[0xff, 0xfe],
        rustix::fs::XattrFlags::empty(),
    )
    .unwrap();
    assert!(matches!(
        probe_text_xattr(&file, ORIGIN_URL_ATTRIBUTE, &mut buf),
        ProbeOutcome::Malformed(MalformedReason::InvalidUtf8)
    ));

    rustix::fs::setxattr(
        &file,
        ORIGIN_URL_ATTRIBUTE,
        b"https://example.com/\x07bell",
        rustix::fs::XattrFlags::empty(),
    )
    .unwrap();
    assert!(matches!(
        probe_text_xattr(&file, ORIGIN_URL_ATTRIBUTE, &mut buf),
        ProbeOutcome::Malformed(MalformedReason::ControlChars)
    ));

    rustix::fs::setxattr(
        &file,
        MIME_TYPE_ATTRIBUTE,
        b"not a valid mime",
        rustix::fs::XattrFlags::empty(),
    )
    .unwrap();
    assert!(matches!(
        probe_mime_type(&file),
        ProbeOutcome::Malformed(MalformedReason::InvalidMime)
    ));

    let oversized_mime = format!("application/{}", "a".repeat(300));
    rustix::fs::setxattr(
        &file,
        MIME_TYPE_ATTRIBUTE,
        oversized_mime.as_bytes(),
        rustix::fs::XattrFlags::empty(),
    )
    .unwrap();
    assert!(matches!(
        probe_mime_type(&file),
        ProbeOutcome::Malformed(MalformedReason::TooLong)
    ));

    // 3. Missing path reports Failed(NotFound) rather than silent Absent.
    let missing = dir.path().join("does-not-exist");
    assert!(matches!(
        probe_mime_type(&missing),
        ProbeOutcome::Failed(ref err) if err.kind() == io::ErrorKind::NotFound
    ));
    assert!(matches!(
        probe_text_xattr(&missing, ORIGIN_URL_ATTRIBUTE, &mut buf),
        ProbeOutcome::Failed(ref err) if err.kind() == io::ErrorKind::NotFound
    ));
}
