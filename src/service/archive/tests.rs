//! Unit, round-trip, encryption, caching, and security tests for `service::archive`.

use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use bzip2::{Compression as BzCompression, write::BzEncoder};
use flate2::{Compression as GzCompression, GzBuilder, write::GzEncoder};
use lzma_rust2::{XzOptions, XzWriter};
use tempfile::tempdir;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};
use zstd::stream::write::Encoder as ZstdEncoder;

use super::*;

fn no_cancel() -> CancellationToken {
    CancellationToken::new()
}

fn make_sample_tree(root: &Path) -> PathBuf {
    let dir = root.join("sample");
    let sub = dir.join("nested");
    fs::create_dir_all(&sub).unwrap();
    fs::write(dir.join("hello.txt"), b"hello archive world").unwrap();
    fs::write(sub.join("data.bin"), vec![42u8; 4096]).unwrap();
    fs::write(sub.join("文档.txt"), "中文内容测试".as_bytes()).unwrap();
    dir
}

#[test]
fn archive_address_uri_round_trip_and_navigation() {
    let archive_path = PathBuf::from("/tmp/my archives/dir!name?/pack#1%.zip");
    let inner = ArchivePath::parse("folder/sub dir/item!#?%文档.txt").unwrap();
    let addr = ArchiveAddress::new(&archive_path, inner.clone());

    let uri = addr.uri();
    assert!(uri.starts_with("archive://"));
    assert!(!uri.contains(' '));
    assert!(!uri.contains('?'));
    assert!(!uri.contains('#'));
    // Exactly one literal `!` separates archive path from inner path.
    assert_eq!(uri.matches('!').count(), 1);

    let parsed = ArchiveAddress::parse(&uri).unwrap();
    assert_eq!(parsed, addr);
    assert_eq!(parsed.name(), "item!#?%文档.txt");

    let parent = parsed.parent().unwrap();
    assert_eq!(parent.inner().as_str(), "folder/sub dir");
    let top = parent.parent().unwrap();
    assert_eq!(top.inner().as_str(), "folder");
    let root = top.parent().unwrap();
    assert!(root.is_root());
    assert!(root.parent().is_none());
    assert_eq!(root.name(), "pack#1%.zip");
    assert_eq!(root.uri().matches('!').count(), 0);
    assert_eq!(ArchiveAddress::parse(&root.uri()).unwrap(), root);

    let child = root.child("docs").unwrap().child("readme.md").unwrap();
    assert_eq!(child.inner().as_str(), "docs/readme.md");
    assert!(root.child("../evil").is_err());
    assert!(root.child("a/b").is_err());
    assert!(ArchivePath::parse("../escape").is_err());
    assert!(ArchivePath::parse("/etc/passwd").is_err());
    assert!(ArchivePath::parse("C:\\Windows\\System32").is_err());
    assert_eq!(
        ArchivePath::sanitize_entry("./dir\\sub//file.txt")
            .unwrap()
            .as_str(),
        "dir/sub/file.txt"
    );
    assert!(ArchiveAddress::parse("file:///tmp/a.zip").is_err());
    assert!(ArchiveAddress::parse("archive://").is_err());
    assert!(ArchiveAddress::parse("archive://%ZZ").is_err());
}

#[cfg(unix)]
#[test]
fn archive_address_preserves_non_utf8_unix_bytes() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};

    let raw_path = PathBuf::from(OsString::from_vec(b"/tmp/dir\xffname/a!b.tar.gz".to_vec()));
    let addr = ArchiveAddress::new(&raw_path, ArchivePath::parse("inside/file.txt").unwrap());
    let uri = addr.uri();
    let parsed = ArchiveAddress::parse(&uri).unwrap();
    assert_eq!(parsed.archive_path(), raw_path.as_path());
    assert_eq!(parsed.inner(), addr.inner());
}

#[test]
fn format_detection_precedence_and_exclusions() {
    let cases = [
        ("a.tar.gz", Some(ArchiveFormat::TarGz)),
        ("a.TGZ", Some(ArchiveFormat::TarGz)),
        ("a.tar.bz2", Some(ArchiveFormat::TarBz2)),
        ("a.tbz2", Some(ArchiveFormat::TarBz2)),
        ("a.tbz", Some(ArchiveFormat::TarBz2)),
        ("a.tar.xz", Some(ArchiveFormat::TarXz)),
        ("a.txz", Some(ArchiveFormat::TarXz)),
        ("a.tar.zst", Some(ArchiveFormat::TarZst)),
        ("a.tzst", Some(ArchiveFormat::TarZst)),
        ("a.zip", Some(ArchiveFormat::Zip)),
        ("a.tar", Some(ArchiveFormat::Tar)),
        ("a.7z", Some(ArchiveFormat::SevenZ)),
        ("server.log.gz", Some(ArchiveFormat::SingleGz)),
        ("dump.bz2", Some(ArchiveFormat::SingleBz2)),
        ("kernel.xz", Some(ArchiveFormat::SingleXz)),
        ("backup.zst", Some(ArchiveFormat::SingleZst)),
        ("icon.svgz", None),
        ("doc.docx", None),
        ("sheet.xlsx", None),
        ("slides.pptx", None),
        ("writer.odt", None),
        ("calc.ods", None),
        ("impress.odp", None),
        ("book.epub", None),
        ("app.apk", None),
        ("lib.jar", None),
        ("ext.xpi", None),
        ("art.kra", None),
    ];
    for (name, expected) in cases {
        assert_eq!(
            detect_format_from_name(OsStr::new(name)),
            expected,
            "mismatch for {name}"
        );
    }

    // Excluded containers stay excluded even when magic bytes are ZIP/gzip.
    let tmp = tempdir().unwrap();
    let docx = tmp.path().join("report.docx");
    fs::write(&docx, b"PK\x03\x04dummy").unwrap();
    assert_eq!(detect_format(&docx).unwrap(), None);

    let svgz = tmp.path().join("logo.svgz");
    fs::write(&svgz, [0x1F, 0x8B, 0x08, 0x00]).unwrap();
    assert_eq!(detect_format(&svgz).unwrap(), None);

    // Magic sniffing detects extensionless archives.
    let unknown_zip = tmp.path().join("blob");
    fs::write(&unknown_zip, b"PK\x03\x04dummy").unwrap();
    assert_eq!(
        detect_format(&unknown_zip).unwrap(),
        Some(ArchiveFormat::Zip)
    );

    assert!(is_supported_archive_mime("application/zip"));
    assert!(is_supported_archive_mime(
        "application/x-zstd-compressed-tar"
    ));
    assert!(is_supported_archive_mime("application/x-7z-compressed"));
    assert!(!is_supported_archive_mime("image/svg+xml-compressed"));
    assert!(!is_supported_archive_mime(
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    ));
    assert!(!is_supported_archive_mime("application/epub+zip"));
}

#[test]
fn round_trip_all_multi_entry_formats() {
    let tmp = tempdir().unwrap();
    let sample = make_sample_tree(tmp.path());
    let formats = [
        (WriteFormat::Zip, ArchiveFormat::Zip),
        (WriteFormat::Tar, ArchiveFormat::Tar),
        (WriteFormat::TarGz, ArchiveFormat::TarGz),
        (WriteFormat::TarBz2, ArchiveFormat::TarBz2),
        (WriteFormat::TarXz, ArchiveFormat::TarXz),
        (WriteFormat::TarZst, ArchiveFormat::TarZst),
        (WriteFormat::SevenZ, ArchiveFormat::SevenZ),
    ];

    for (write_fmt, expected_fmt) in formats {
        let archive_path = tmp.path().join(format!("out{}", write_fmt.extension()));
        let (tx, rx) = watch::channel(Progress::default());
        let create_opts = CreateOptions {
            format: write_fmt,
            level: CompressionLevel::Fast,
            password: None,
            encrypt_filenames: false,
        };
        let report = create_archive(
            std::slice::from_ref(&sample),
            &archive_path,
            &create_opts,
            &no_cancel(),
            Some(&tx),
        )
        .unwrap();
        assert!(report.entries_written >= 4, "format {write_fmt:?}");
        assert!(rx.borrow().entries_done >= 4, "format {write_fmt:?}");

        let index = read::index_archive(&archive_path, None, &no_cancel()).unwrap();
        assert_eq!(index.format(), expected_fmt);
        assert!(!index.is_encrypted());
        let top = index.top_level_entries();
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].name, "sample");
        assert_eq!(top[0].kind, EntryKind::Directory);

        let nested_dir = ArchivePath::parse("sample/nested").unwrap();
        let nested_items = index.list_dir(&nested_dir).unwrap();
        assert_eq!(nested_items.len(), 2);

        // Extract all and verify bytes.
        let dest = tmp.path().join(format!(
            "extract-{}",
            write_fmt.extension().replace('.', "_")
        ));
        let extract_report = extract_all(
            &archive_path,
            &dest,
            &ExtractOptions::default(),
            &no_cancel(),
            None,
        )
        .unwrap();
        assert!(!extract_report.cancelled);
        assert_eq!(
            fs::read(dest.join("sample/hello.txt")).unwrap(),
            b"hello archive world"
        );
        assert_eq!(
            fs::read(dest.join("sample/nested/data.bin")).unwrap(),
            vec![42u8; 4096]
        );
        assert_eq!(
            fs::read_to_string(dest.join("sample/nested/文档.txt")).unwrap(),
            "中文内容测试"
        );

        // Extract single entry for preview.
        let preview = tmp.path().join(format!(
            "preview-{}",
            write_fmt.extension().replace('.', "_")
        ));
        let bytes = extract_single_to_file(
            &archive_path,
            &ArchivePath::parse("sample/hello.txt").unwrap(),
            &preview,
            None,
            1024,
            &no_cancel(),
        )
        .unwrap();
        assert_eq!(bytes, 19);
        assert_eq!(fs::read(&preview).unwrap(), b"hello archive world");

        // Selective directory extraction with strip_prefix.
        let partial = tmp.path().join(format!(
            "partial-{}",
            write_fmt.extension().replace('.', "_")
        ));
        let opts = ExtractOptions {
            strip_prefix: Some(ArchivePath::parse("sample").unwrap()),
            ..ExtractOptions::default()
        };
        extract_entries(
            &archive_path,
            &[nested_dir],
            &partial,
            &opts,
            &no_cancel(),
            None,
        )
        .unwrap();
        assert!(partial.join("nested/data.bin").is_file());
        assert!(!partial.join("hello.txt").exists());
    }
}

#[test]
fn single_file_formats_index_without_full_decompress_and_extract() {
    let tmp = tempdir().unwrap();
    // Highly compressible 2 MiB buffer verifies O(1) header indexing without decompressing.
    let payload = vec![b'A'; 2 * 1024 * 1024];

    // 1. Gzip with FNAME containing a directory traversal attempt (sanitized to leaf).
    let gz_path = tmp.path().join("outer.gz");
    {
        let f = File::create(&gz_path).unwrap();
        let mut enc = GzBuilder::new()
            .filename("../../evil/server.log")
            .mtime(1_700_000_000)
            .write(f, GzCompression::fast());
        enc.write_all(&payload).unwrap();
        enc.finish().unwrap();
    }
    let gz_idx = read::index_archive(&gz_path, None, &no_cancel()).unwrap();
    assert_eq!(gz_idx.format(), ArchiveFormat::SingleGz);
    let gz_entry = &gz_idx.top_level_entries()[0];
    assert_eq!(gz_entry.name, "server.log");
    assert_eq!(gz_entry.size, None);
    assert_eq!(
        gz_entry.compressed_size,
        Some(fs::metadata(&gz_path).unwrap().len())
    );
    assert!(gz_entry.modified.is_some());

    let gz_out = tmp.path().join("out.log");
    let written = extract_single_to_file(
        &gz_path,
        &gz_entry.inner_path,
        &gz_out,
        None,
        4 * 1024 * 1024,
        &no_cancel(),
    )
    .unwrap();
    assert_eq!(written, payload.len() as u64);

    // 1b. Gzip without FNAME strips `.gz`.
    let gz_nofname = tmp.path().join("app.txt.gz");
    {
        let f = File::create(&gz_nofname).unwrap();
        let mut enc = GzEncoder::new(f, GzCompression::fast());
        enc.write_all(b"plain").unwrap();
        enc.finish().unwrap();
    }
    let nofname_idx = read::index_archive(&gz_nofname, None, &no_cancel()).unwrap();
    assert_eq!(nofname_idx.top_level_entries()[0].name, "app.txt");

    // 2. Bzip2
    let bz_path = tmp.path().join("notes.txt.bz2");
    {
        let f = File::create(&bz_path).unwrap();
        let mut enc = BzEncoder::new(f, BzCompression::fast());
        enc.write_all(b"bzip2 content").unwrap();
        enc.finish().unwrap();
    }
    let bz_idx = read::index_archive(&bz_path, None, &no_cancel()).unwrap();
    assert_eq!(bz_idx.format(), ArchiveFormat::SingleBz2);
    assert_eq!(bz_idx.top_level_entries()[0].name, "notes.txt");
    assert_eq!(bz_idx.top_level_entries()[0].size, None);
    assert_eq!(
        bz_idx.top_level_entries()[0].compressed_size,
        Some(fs::metadata(&bz_path).unwrap().len())
    );
    let bz_dest = tmp.path().join("bz-out");
    extract_all(
        &bz_path,
        &bz_dest,
        &ExtractOptions::default(),
        &no_cancel(),
        None,
    )
    .unwrap();
    assert_eq!(
        fs::read(bz_dest.join("notes.txt")).unwrap(),
        b"bzip2 content"
    );

    // 3. XZ (exact uncompressed size from footer index in O(1)).
    let xz_path = tmp.path().join("data.bin.xz");
    {
        let f = File::create(&xz_path).unwrap();
        let mut enc = XzWriter::new(f, XzOptions::with_preset(1)).unwrap();
        enc.write_all(&payload).unwrap();
        enc.finish().unwrap();
    }
    let xz_idx = read::index_archive(&xz_path, None, &no_cancel()).unwrap();
    assert_eq!(xz_idx.format(), ArchiveFormat::SingleXz);
    assert_eq!(xz_idx.top_level_entries()[0].name, "data.bin");
    assert_eq!(
        xz_idx.top_level_entries()[0].size,
        Some(payload.len() as u64)
    );

    // 4. Zstd (exact uncompressed size from frame header in O(1)).
    let zst_path = tmp.path().join("stream.log.zst");
    {
        let f = File::create(&zst_path).unwrap();
        let mut enc = ZstdEncoder::new(f, 1).unwrap();
        enc.set_pledged_src_size(Some(payload.len() as u64))
            .unwrap();
        enc.write_all(&payload).unwrap();
        enc.finish().unwrap();
    }
    let zst_idx = read::index_archive(&zst_path, None, &no_cancel()).unwrap();
    assert_eq!(zst_idx.format(), ArchiveFormat::SingleZst);
    assert_eq!(zst_idx.top_level_entries()[0].name, "stream.log");
    assert_eq!(
        zst_idx.top_level_entries()[0].size,
        Some(payload.len() as u64)
    );
}

#[test]
fn non_utf8_gbk_zip_filename_decodes_cleanly() {
    let tmp = tempdir().unwrap();
    let zip_path = tmp.path().join("gbk.zip");
    // Build a valid stored ZIP archive with raw GBK bytes ("测试.txt") and bit 11 unset.
    let (gbk_bytes, _, _) = encoding_rs::GB18030.encode("测试.txt");
    let raw_zip = build_raw_stored_zip(&gbk_bytes, b"ok");
    fs::write(&zip_path, raw_zip).unwrap();

    let index = read::index_archive(&zip_path, None, &no_cancel()).unwrap();
    let entries = index.top_level_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "测试.txt");

    let out = tmp.path().join("gbk-out");
    extract_all(
        &zip_path,
        &out,
        &ExtractOptions::default(),
        &no_cancel(),
        None,
    )
    .unwrap();
    assert_eq!(fs::read(out.join("测试.txt")).unwrap(), b"ok");
}

#[test]
fn encrypted_zip_and_sevenz_password_lifecycle() {
    let tmp = tempdir().unwrap();
    let src_file = tmp.path().join("secret.txt");
    fs::write(&src_file, b"top secret payload").unwrap();

    // Encrypted ZIP (AES-256).
    let zip_path = tmp.path().join("secret.zip");
    create_archive(
        std::slice::from_ref(&src_file),
        &zip_path,
        &CreateOptions {
            format: WriteFormat::Zip,
            level: CompressionLevel::Fast,
            password: Some("hunter2".to_owned()),
            encrypt_filenames: false,
        },
        &no_cancel(),
        None,
    )
    .unwrap();

    let zip_idx = read::index_archive(&zip_path, None, &no_cancel()).unwrap();
    assert!(zip_idx.is_encrypted());
    assert!(
        zip_idx
            .entry(&ArchivePath::parse("secret.txt").unwrap())
            .unwrap()
            .encrypted
    );

    let dest_zip = tmp.path().join("out-zip");
    assert!(matches!(
        extract_all(
            &zip_path,
            &dest_zip,
            &ExtractOptions::default(),
            &no_cancel(),
            None
        ),
        Err(Error::PasswordRequired)
    ));
    assert!(matches!(
        extract_all(
            &zip_path,
            &dest_zip,
            &ExtractOptions {
                password: Some("wrong".to_owned()),
                ..ExtractOptions::default()
            },
            &no_cancel(),
            None
        ),
        Err(Error::WrongPassword)
    ));
    extract_all(
        &zip_path,
        &dest_zip,
        &ExtractOptions {
            password: Some("hunter2".to_owned()),
            ..ExtractOptions::default()
        },
        &no_cancel(),
        None,
    )
    .unwrap();
    assert_eq!(
        fs::read(dest_zip.join("secret.txt")).unwrap(),
        b"top secret payload"
    );

    // Encrypted 7z WITH encrypted filenames (headers).
    let sz_path = tmp.path().join("secret.7z");
    create_archive(
        std::slice::from_ref(&src_file),
        &sz_path,
        &CreateOptions {
            format: WriteFormat::SevenZ,
            level: CompressionLevel::Fast,
            password: Some("swordfish".to_owned()),
            encrypt_filenames: true,
        },
        &no_cancel(),
        None,
    )
    .unwrap();

    assert!(matches!(
        read::index_archive(&sz_path, None, &no_cancel()),
        Err(Error::PasswordRequired)
    ));
    assert!(matches!(
        read::index_archive(&sz_path, Some("nope"), &no_cancel()),
        Err(Error::WrongPassword)
    ));
    let sz_idx = read::index_archive(&sz_path, Some("swordfish"), &no_cancel()).unwrap();
    assert!(sz_idx.is_encrypted());

    let dest_sz = tmp.path().join("out-7z");
    extract_all(
        &sz_path,
        &dest_sz,
        &ExtractOptions {
            password: Some("swordfish".to_owned()),
            ..ExtractOptions::default()
        },
        &no_cancel(),
        None,
    )
    .unwrap();
    assert_eq!(
        fs::read(dest_sz.join("secret.txt")).unwrap(),
        b"top secret payload"
    );
}

#[test]
fn security_zip_slip_absolute_path_and_symlink_escape_rejected() {
    let tmp = tempdir().unwrap();

    // 1. Zip Slip `../evil.txt`.
    let slip_zip = tmp.path().join("slip.zip");
    {
        let f = File::create(&slip_zip).unwrap();
        let mut w = ZipWriter::new(f);
        w.start_file("../evil.txt", SimpleFileOptions::default())
            .unwrap();
        w.write_all(b"pwned").unwrap();
        w.finish().unwrap();
    }
    assert!(matches!(
        read::index_archive(&slip_zip, None, &no_cancel()),
        Err(Error::PathTraversal(_))
    ));
    let dest = tmp.path().join("dest1");
    assert!(matches!(
        extract_all(
            &slip_zip,
            &dest,
            &ExtractOptions::default(),
            &no_cancel(),
            None
        ),
        Err(Error::PathTraversal(_))
    ));
    assert!(!tmp.path().join("evil.txt").exists());

    // 2. Absolute path `/etc/evil`.
    let abs_zip = tmp.path().join("abs.zip");
    fs::write(&abs_zip, build_raw_stored_zip(b"/etc/evil", b"nope")).unwrap();
    assert!(matches!(
        read::index_archive(&abs_zip, None, &no_cancel()),
        Err(Error::PathTraversal(_))
    ));

    // 3. Symlink escape in tar.
    let sym_tar = tmp.path().join("escape.tar");
    {
        let f = File::create(&sym_tar).unwrap();
        let mut builder = ::tar::Builder::new(f);
        let mut header = ::tar::Header::new_gnu();
        header.set_entry_type(::tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_cksum();
        builder
            .append_link(&mut header, "sub/bad_link", "../../outside")
            .unwrap();
        builder.finish().unwrap();
    }
    let sym_dest = tmp.path().join("sym-dest");
    assert!(matches!(
        extract_all(
            &sym_tar,
            &sym_dest,
            &ExtractOptions::default(),
            &no_cancel(),
            None
        ),
        Err(Error::PathTraversal(_))
    ));

    // 4. Refuse writing through an existing symlink directory inside dest_dir.
    #[cfg(unix)]
    {
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        let victim = outside.join("victim.txt");
        fs::write(&victim, b"keep-me").unwrap();
        let trap_dest = tmp.path().join("trap");
        fs::create_dir_all(&trap_dest).unwrap();
        std::os::unix::fs::symlink(&outside, trap_dest.join("dir")).unwrap();

        let good_zip = tmp.path().join("dir.zip");
        {
            let f = File::create(&good_zip).unwrap();
            let mut w = ZipWriter::new(f);
            w.start_file("dir/file.txt", SimpleFileOptions::default())
                .unwrap();
            w.write_all(b"escaped?").unwrap();
            w.start_file("dir/victim.txt", SimpleFileOptions::default())
                .unwrap();
            w.write_all(b"clobbered?").unwrap();
            w.finish().unwrap();
        }
        assert!(matches!(
            extract_all(
                &good_zip,
                &trap_dest,
                &ExtractOptions::default(),
                &no_cancel(),
                None
            ),
            Err(Error::PathTraversal(_))
        ));
        assert!(!outside.join("file.txt").exists());
        assert_eq!(fs::read(&victim).unwrap(), b"keep-me");

        // Also ensure symlink-entry Overwrite cannot unlink a target inside a symlinked parent.
        let outside_link = outside.join("victim_link");
        std::os::unix::fs::symlink(&victim, &outside_link).unwrap();
        let link_overwrite_tar = tmp.path().join("link-overwrite.tar");
        {
            let f = File::create(&link_overwrite_tar).unwrap();
            let mut builder = ::tar::Builder::new(f);
            let mut header = ::tar::Header::new_gnu();
            header.set_entry_type(::tar::EntryType::Symlink);
            header.set_size(0);
            header.set_mode(0o777);
            header.set_cksum();
            builder
                .append_link(&mut header, "dir/victim_link", "ok")
                .unwrap();
            builder.finish().unwrap();
        }
        assert!(matches!(
            extract_all(
                &link_overwrite_tar,
                &trap_dest,
                &ExtractOptions {
                    conflict: ConflictPolicy::Overwrite,
                    ..ExtractOptions::default()
                },
                &no_cancel(),
                None
            ),
            Err(Error::PathTraversal(_))
        ));
        assert!(fs::symlink_metadata(&outside_link).is_ok());
        assert_eq!(fs::read(&victim).unwrap(), b"keep-me");
    }

    // 5. Symlink-chain escapes (forward, reverse, and pre-existing) are rejected.
    #[cfg(unix)]
    {
        let build_symlink_tar = |path: &Path, links: &[(&str, &str)]| {
            let f = File::create(path).unwrap();
            let mut builder = ::tar::Builder::new(f);
            for (name, target) in links {
                let mut header = ::tar::Header::new_gnu();
                header.set_entry_type(::tar::EntryType::Symlink);
                header.set_size(0);
                header.set_mode(0o777);
                header.set_cksum();
                builder.append_link(&mut header, name, target).unwrap();
            }
            builder.finish().unwrap();
        };

        let fwd_tar = tmp.path().join("chain-fwd.tar");
        build_symlink_tar(&fwd_tar, &[("a/up", ".."), ("a/esc", "up/..")]);
        let fwd_dest = tmp.path().join("chain-fwd-dest");
        assert!(matches!(
            extract_all(
                &fwd_tar,
                &fwd_dest,
                &ExtractOptions::default(),
                &no_cancel(),
                None
            ),
            Err(Error::PathTraversal(_))
        ));
        assert!(fs::symlink_metadata(fwd_dest.join("a/esc")).is_err());

        let rev_tar = tmp.path().join("chain-rev.tar");
        build_symlink_tar(&rev_tar, &[("a/esc", "up/.."), ("a/up", "..")]);
        let rev_dest = tmp.path().join("chain-rev-dest");
        assert!(matches!(
            extract_all(
                &rev_tar,
                &rev_dest,
                &ExtractOptions::default(),
                &no_cancel(),
                None
            ),
            Err(Error::PathTraversal(_))
        ));
        assert!(fs::symlink_metadata(rev_dest.join("a/up")).is_err());

        let pre_tar = tmp.path().join("chain-pre.tar");
        build_symlink_tar(&pre_tar, &[("a/esc", "up/..")]);
        let pre_dest = tmp.path().join("chain-pre-dest");
        fs::create_dir_all(pre_dest.join("a")).unwrap();
        std::os::unix::fs::symlink("..", pre_dest.join("a/up")).unwrap();
        assert!(matches!(
            extract_all(
                &pre_tar,
                &pre_dest,
                &ExtractOptions::default(),
                &no_cancel(),
                None
            ),
            Err(Error::PathTraversal(_))
        ));
        assert!(fs::symlink_metadata(pre_dest.join("a/esc")).is_err());

        // Single-entry extraction rejects symlinks cleanly in both TAR and ZIP.
        let single_out = tmp.path().join("single-sym");
        assert!(matches!(
            extract_single_to_file(
                &pre_tar,
                &ArchivePath::parse("a/esc").unwrap(),
                &single_out,
                None,
                1024,
                &no_cancel()
            ),
            Err(Error::InvalidArchive(_))
        ));
        assert!(!single_out.exists());

        let sym_zip = tmp.path().join("single-sym.zip");
        {
            let f = File::create(&sym_zip).unwrap();
            let mut w = ZipWriter::new(f);
            w.add_symlink("link", "target.txt", SimpleFileOptions::default())
                .unwrap();
            w.finish().unwrap();
        }
        assert!(matches!(
            extract_single_to_file(
                &sym_zip,
                &ArchivePath::parse("link").unwrap(),
                &single_out,
                None,
                1024,
                &no_cancel()
            ),
            Err(Error::InvalidArchive(_))
        ));
        assert!(!single_out.exists());
    }
}

#[test]
fn debug_impls_redact_passwords_and_rename_preserves_compound_ext() {
    let extract_opts = ExtractOptions {
        password: Some("super-secret-extract".to_owned()),
        ..ExtractOptions::default()
    };
    let extract_dbg = format!("{extract_opts:?}");
    assert!(!extract_dbg.contains("super-secret-extract"));
    assert!(extract_dbg.contains("[REDACTED]"));
    assert!(extract_dbg.contains("max_compression_ratio"));
    assert!(extract_dbg.contains("ratio_check_min_bytes"));
    assert!(format!("{:?}", ExtractOptions::default()).contains("password: None"));
    assert_eq!(ExtractOptions::default().max_total_bytes, None);
    assert_eq!(
        ExtractOptions::default().max_compression_ratio,
        Some(extract::DEFAULT_MAX_COMPRESSION_RATIO)
    );
    assert_eq!(
        ExtractOptions::default().ratio_check_min_bytes,
        extract::DEFAULT_BOMB_RATIO_MIN_BYTES
    );

    let create_opts = CreateOptions {
        password: Some("super-secret-create".to_owned()),
        ..CreateOptions::default()
    };
    let create_dbg = format!("{create_opts:?}");
    assert!(!create_dbg.contains("super-secret-create"));
    assert!(create_dbg.contains("[REDACTED]"));
    assert!(format!("{:?}", CreateOptions::default()).contains("password: None"));

    let tmp = tempdir().unwrap();
    let compound_zip = tmp.path().join("compound.zip");
    {
        let f = File::create(&compound_zip).unwrap();
        let mut w = ZipWriter::new(f);
        w.start_file("foo.tar.gz", SimpleFileOptions::default())
            .unwrap();
        w.write_all(b"new").unwrap();
        w.finish().unwrap();
    }
    let dest = tmp.path().join("rename-dest");
    fs::create_dir_all(&dest).unwrap();
    fs::write(dest.join("foo.tar.gz"), b"old").unwrap();
    extract_all(
        &compound_zip,
        &dest,
        &ExtractOptions {
            conflict: ConflictPolicy::Rename,
            ..ExtractOptions::default()
        },
        &no_cancel(),
        None,
    )
    .unwrap();
    assert_eq!(fs::read(dest.join("foo.tar.gz")).unwrap(), b"old");
    assert_eq!(fs::read(dest.join("foo (1).tar.gz")).unwrap(), b"new");
}

#[test]
fn bomb_limit_cancellation_conflicts_and_self_inclusion_guards() {
    let tmp = tempdir().unwrap();

    // 1. Zip bomb max_bytes limit removes partial preview file.
    let gz_path = tmp.path().join("big.txt.gz");
    {
        let f = File::create(&gz_path).unwrap();
        let mut enc = GzEncoder::new(f, GzCompression::fast());
        enc.write_all(&vec![b'Z'; 128 * 1024]).unwrap();
        enc.finish().unwrap();
    }
    let preview = tmp.path().join("preview.txt");
    assert!(matches!(
        extract_single_to_file(
            &gz_path,
            &ArchivePath::parse("big.txt").unwrap(),
            &preview,
            None,
            4096,
            &no_cancel()
        ),
        Err(Error::LimitExceeded(_))
    ));
    assert!(!preview.exists());

    // 2. Pre-cancelled extraction reports cancelled and creates nothing.
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let dest = tmp.path().join("cancel-dest");
    let report = extract_all(
        &gz_path,
        &dest,
        &ExtractOptions::default(),
        &cancelled,
        None,
    )
    .unwrap();
    assert!(report.cancelled);
    assert!(report.extracted.is_empty());

    // 3. Cancelled archive creation leaves no temp files behind.
    let src_dir = make_sample_tree(tmp.path());
    let out_dir = tmp.path().join("out-cancel");
    fs::create_dir_all(&out_dir).unwrap();
    let out_zip = out_dir.join("never.zip");
    assert!(matches!(
        create_archive(
            std::slice::from_ref(&src_dir),
            &out_zip,
            &CreateOptions::default(),
            &cancelled,
            None
        ),
        Err(Error::Cancelled)
    ));
    assert!(!out_zip.exists());
    assert_eq!(fs::read_dir(&out_dir).unwrap().count(), 0);

    // 4. Destination inside source directory is rejected (without creating missing subdirs).
    let inside_dest = src_dir.join("self.zip");
    assert!(matches!(
        create_archive(
            std::slice::from_ref(&src_dir),
            &inside_dest,
            &CreateOptions::default(),
            &no_cancel(),
            None
        ),
        Err(Error::DestinationInsideSource { .. })
    ));
    let nested_inside_dir = src_dir.join("new_sub");
    let nested_inside_dest = nested_inside_dir.join("self.zip");
    assert!(matches!(
        create_archive(
            &[src_dir],
            &nested_inside_dest,
            &CreateOptions::default(),
            &no_cancel(),
            None
        ),
        Err(Error::DestinationInsideSource { .. })
    ));
    assert!(!nested_inside_dir.exists());

    // 5. Conflict policies: Skip, Rename, Fail, Overwrite.
    let one_zip = tmp.path().join("one.zip");
    {
        let f = File::create(&one_zip).unwrap();
        let mut w = ZipWriter::new(f);
        w.start_file("note.txt", SimpleFileOptions::default())
            .unwrap();
        w.write_all(b"new").unwrap();
        w.finish().unwrap();
    }
    let conflict_dir = tmp.path().join("conflicts");
    fs::create_dir_all(&conflict_dir).unwrap();
    fs::write(conflict_dir.join("note.txt"), b"old").unwrap();

    let skip_rep = extract_all(
        &one_zip,
        &conflict_dir,
        &ExtractOptions {
            conflict: ConflictPolicy::Skip,
            ..ExtractOptions::default()
        },
        &no_cancel(),
        None,
    )
    .unwrap();
    assert_eq!(skip_rep.skipped.len(), 1);
    assert_eq!(fs::read(conflict_dir.join("note.txt")).unwrap(), b"old");

    assert!(matches!(
        extract_all(
            &one_zip,
            &conflict_dir,
            &ExtractOptions {
                conflict: ConflictPolicy::Fail,
                ..ExtractOptions::default()
            },
            &no_cancel(),
            None
        ),
        Err(Error::AlreadyExists(_))
    ));

    extract_all(
        &one_zip,
        &conflict_dir,
        &ExtractOptions {
            conflict: ConflictPolicy::Rename,
            ..ExtractOptions::default()
        },
        &no_cancel(),
        None,
    )
    .unwrap();
    assert_eq!(fs::read(conflict_dir.join("note.txt")).unwrap(), b"old");
    assert_eq!(fs::read(conflict_dir.join("note (1).txt")).unwrap(), b"new");

    extract_all(
        &one_zip,
        &conflict_dir,
        &ExtractOptions {
            conflict: ConflictPolicy::Overwrite,
            ..ExtractOptions::default()
        },
        &no_cancel(),
        None,
    )
    .unwrap();
    assert_eq!(fs::read(conflict_dir.join("note.txt")).unwrap(), b"new");
}

#[test]
fn zip64_heuristic_covers_all_branches() {
    assert!(!create::should_use_zip64(1024, 2048, 10));
    assert!(!create::should_use_zip64(
        u32::MAX as u64,
        3_500_000_000,
        60_000
    ));
    assert!(create::should_use_zip64(u32::MAX as u64 + 1, 0, 1));
    assert!(create::should_use_zip64(1024, 3_500_000_001, 2));
    assert!(create::should_use_zip64(1, 60_001, 60_001));
}

#[test]
fn compression_worker_threads_bounds_and_multithreaded_round_trip() {
    let cases = [(0, 1), (1, 1), (2, 1), (4, 3), (8, 7), (16, 8), (64, 8)];
    for (parallelism, expected) in cases {
        assert_eq!(
            create::compression_worker_threads(parallelism),
            expected,
            "parallelism={parallelism}"
        );
    }

    // Exercise >1 MiB payload across .tar.zst and .tar.xz to cover multi-block MT encoding.
    let tmp = tempdir().unwrap();
    let big_file = tmp.path().join("payload.bin");
    let data: Vec<u8> = (0..(2 * 1024 * 1024))
        .map(|i| ((i * 31) ^ (i >> 7)) as u8)
        .collect();
    fs::write(&big_file, &data).unwrap();

    for fmt in [WriteFormat::TarZst, WriteFormat::TarXz] {
        let archive_path = tmp.path().join(format!("mt{}", fmt.extension()));
        create_archive(
            std::slice::from_ref(&big_file),
            &archive_path,
            &CreateOptions {
                format: fmt,
                level: CompressionLevel::Fast,
                password: None,
                encrypt_filenames: false,
            },
            &no_cancel(),
            None,
        )
        .unwrap();
        let dest = tmp
            .path()
            .join(format!("mt-out-{}", fmt.extension().replace('.', "_")));
        extract_all(
            &archive_path,
            &dest,
            &ExtractOptions::default(),
            &no_cancel(),
            None,
        )
        .unwrap();
        assert_eq!(fs::read(dest.join("payload.bin")).unwrap(), data, "{fmt:?}");
    }
}

#[test]
fn ratio_bomb_guard_and_disk_space_precheck() {
    let tmp = tempdir().unwrap();

    // High-ratio compressible gzip file (~512 KiB zeros compresses to <1 KiB).
    let bomb_gz = tmp.path().join("zeros.bin.gz");
    {
        let f = File::create(&bomb_gz).unwrap();
        let mut enc = GzEncoder::new(f, GzCompression::best());
        enc.write_all(&vec![0u8; 512 * 1024]).unwrap();
        enc.finish().unwrap();
    }
    let bomb_size = fs::metadata(&bomb_gz).unwrap().len();
    assert!(
        bomb_size < 4096,
        "expected high compression ratio, got {bomb_size}"
    );

    // 1. Triggers when extracted size >= ratio_check_min_bytes and ratio > max_compression_ratio.
    let bomb_dest = tmp.path().join("bomb-dest");
    let bomb_opts = ExtractOptions {
        max_total_bytes: None,
        max_compression_ratio: Some(200),
        ratio_check_min_bytes: 256 * 1024,
        ..ExtractOptions::default()
    };
    assert!(matches!(
        extract_all(&bomb_gz, &bomb_dest, &bomb_opts, &no_cancel(), None),
        Err(Error::LimitExceeded(_))
    ));
    assert!(!bomb_dest.join("zeros.bin").exists());

    // 2. Tiny high-ratio file below ratio_check_min_bytes is allowed.
    let allowed_small_dest = tmp.path().join("small-dest");
    let high_floor_opts = ExtractOptions {
        max_total_bytes: None,
        max_compression_ratio: Some(5),
        ratio_check_min_bytes: 2 * 1024 * 1024,
        ..ExtractOptions::default()
    };
    extract_all(
        &bomb_gz,
        &allowed_small_dest,
        &high_floor_opts,
        &no_cancel(),
        None,
    )
    .unwrap();
    assert_eq!(
        fs::metadata(allowed_small_dest.join("zeros.bin"))
            .unwrap()
            .len(),
        512 * 1024
    );

    // 3. Low-ratio archive extracts cleanly past a small ratio_check_min_bytes.
    let stored_zip = tmp.path().join("stored.zip");
    let stored_payload = vec![0xABu8; 256 * 1024];
    {
        let f = File::create(&stored_zip).unwrap();
        let mut w = ZipWriter::new(f);
        w.start_file(
            "blob.bin",
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )
        .unwrap();
        w.write_all(&stored_payload).unwrap();
        w.finish().unwrap();
    }
    let stored_dest = tmp.path().join("stored-dest");
    let low_floor_opts = ExtractOptions {
        max_total_bytes: None,
        max_compression_ratio: Some(2),
        ratio_check_min_bytes: 64 * 1024,
        ..ExtractOptions::default()
    };
    extract_all(
        &stored_zip,
        &stored_dest,
        &low_floor_opts,
        &no_cancel(),
        None,
    )
    .unwrap();
    assert_eq!(
        fs::read(stored_dest.join("blob.bin")).unwrap(),
        stored_payload
    );

    // 4. check_disk_space pure helper.
    assert!(matches!(
        extract::check_disk_space(Some(101), Some(100)),
        Err(Error::InsufficientSpace {
            required: 101,
            available: 100
        })
    ));
    assert!(extract::check_disk_space(Some(100), Some(100)).is_ok());
    assert!(extract::check_disk_space(Some(50), Some(100)).is_ok());
    assert!(extract::check_disk_space(None, Some(10)).is_ok());
    assert!(extract::check_disk_space(Some(100), None).is_ok());
    assert!(extract::check_disk_space(None, None).is_ok());
}

#[test]
fn pure_tar_seek_indexing_and_extract_bytes_total_progress() {
    let tmp = tempdir().unwrap();
    let tar_path = tmp.path().join("seek.tar");
    let payload = vec![7u8; 300 * 1024];
    {
        let f = File::create(&tar_path).unwrap();
        let mut builder = ::tar::Builder::new(f);

        let mut dir_hdr = ::tar::Header::new_gnu();
        dir_hdr.set_entry_type(::tar::EntryType::Directory);
        dir_hdr.set_size(0);
        dir_hdr.set_mode(0o755);
        dir_hdr.set_mtime(1_700_000_123);
        dir_hdr.set_cksum();
        builder
            .append_data(&mut dir_hdr, "dir", Cursor::new(&[]))
            .unwrap();

        let mut file_hdr = ::tar::Header::new_gnu();
        file_hdr.set_entry_type(::tar::EntryType::Regular);
        file_hdr.set_size(payload.len() as u64);
        file_hdr.set_mode(0o644);
        file_hdr.set_mtime(1_700_000_456);
        file_hdr.set_cksum();
        builder
            .append_data(&mut file_hdr, "dir/big.bin", Cursor::new(&payload))
            .unwrap();

        let mut sym_hdr = ::tar::Header::new_gnu();
        sym_hdr.set_entry_type(::tar::EntryType::Symlink);
        sym_hdr.set_size(0);
        sym_hdr.set_mode(0o777);
        sym_hdr.set_cksum();
        builder
            .append_link(&mut sym_hdr, "dir/link", "big.bin")
            .unwrap();
        builder.finish().unwrap();
    }

    let idx = read::index_archive(&tar_path, None, &no_cancel()).unwrap();
    assert_eq!(idx.format(), ArchiveFormat::Tar);
    let dir = idx.entry(&ArchivePath::parse("dir").unwrap()).unwrap();
    assert_eq!(dir.kind, EntryKind::Directory);
    let file = idx
        .entry(&ArchivePath::parse("dir/big.bin").unwrap())
        .unwrap();
    assert_eq!(file.kind, EntryKind::File);
    assert_eq!(file.size, Some(payload.len() as u64));
    assert_eq!(
        file.modified,
        Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_456))
    );
    let sym = idx.entry(&ArchivePath::parse("dir/link").unwrap()).unwrap();
    assert_eq!(sym.kind, EntryKind::SymbolicLink);
    assert_eq!(sym.symlink_target.as_deref(), Some("big.bin"));

    // Cancellation honored on pure tar Seek indexing.
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(
        read::index_archive(&tar_path, None, &cancelled),
        Err(Error::Cancelled)
    ));

    // Zip Slip rejected on pure tar Seek indexing.
    let slip_tar = tmp.path().join("slip.tar");
    {
        let mut raw = vec![0u8; 2048];
        let name = b"../escape.txt";
        raw[..name.len()].copy_from_slice(name);
        raw[100..108].copy_from_slice(b"0000644\0");
        raw[124..136].copy_from_slice(b"00000000001\0");
        raw[148..156].copy_from_slice(b"        ");
        raw[156] = b'0';
        raw[257..263].copy_from_slice(b"ustar\0");
        raw[263..265].copy_from_slice(b"00");
        let sum: u32 = raw[..512].iter().map(|&b| u32::from(b)).sum();
        let cksum = format!("{sum:06o}\0 ");
        raw[148..156].copy_from_slice(cksum.as_bytes());
        raw[512] = b'x';
        fs::write(&slip_tar, raw).unwrap();
    }
    assert!(matches!(
        read::index_archive(&slip_tar, None, &no_cancel()),
        Err(Error::PathTraversal(_))
    ));

    // bytes_total populated for zip & 7z & xz, None for tar.
    let (tar_tx, tar_rx) = watch::channel(Progress::default());
    extract_all(
        &tar_path,
        &tmp.path().join("tar-out"),
        &ExtractOptions::default(),
        &no_cancel(),
        Some(&tar_tx),
    )
    .unwrap();
    assert_eq!(tar_rx.borrow().bytes_total, None);

    let zip_path = tmp.path().join("prog.zip");
    {
        let f = File::create(&zip_path).unwrap();
        let mut w = ZipWriter::new(f);
        w.start_file("a.bin", SimpleFileOptions::default()).unwrap();
        w.write_all(&payload).unwrap();
        w.finish().unwrap();
    }
    let (zip_tx, zip_rx) = watch::channel(Progress::default());
    extract_all(
        &zip_path,
        &tmp.path().join("zip-out"),
        &ExtractOptions::default(),
        &no_cancel(),
        Some(&zip_tx),
    )
    .unwrap();
    assert_eq!(zip_rx.borrow().bytes_total, Some(payload.len() as u64));
    assert_eq!(zip_rx.borrow().bytes_done, payload.len() as u64);

    let src_file = tmp.path().join("src.bin");
    fs::write(&src_file, &payload).unwrap();
    let sz_path = tmp.path().join("prog.7z");
    create_archive(
        std::slice::from_ref(&src_file),
        &sz_path,
        &CreateOptions {
            format: WriteFormat::SevenZ,
            level: CompressionLevel::Fast,
            password: None,
            encrypt_filenames: false,
        },
        &no_cancel(),
        None,
    )
    .unwrap();
    let (sz_tx, sz_rx) = watch::channel(Progress::default());
    extract_all(
        &sz_path,
        &tmp.path().join("sz-out"),
        &ExtractOptions::default(),
        &no_cancel(),
        Some(&sz_tx),
    )
    .unwrap();
    assert_eq!(sz_rx.borrow().bytes_total, Some(payload.len() as u64));
    assert_eq!(sz_rx.borrow().bytes_done, payload.len() as u64);

    let xz_path = tmp.path().join("single.bin.xz");
    {
        let f = File::create(&xz_path).unwrap();
        let mut enc = XzWriter::new(f, XzOptions::with_preset(1)).unwrap();
        enc.write_all(&payload).unwrap();
        enc.finish().unwrap();
    }
    let (xz_tx, xz_rx) = watch::channel(Progress::default());
    extract_all(
        &xz_path,
        &tmp.path().join("xz-out"),
        &ExtractOptions::default(),
        &no_cancel(),
        Some(&xz_tx),
    )
    .unwrap();
    assert_eq!(xz_rx.borrow().bytes_total, Some(payload.len() as u64));
    assert_eq!(xz_rx.borrow().bytes_done, payload.len() as u64);
}

#[test]
fn cache_hits_invalidates_on_change_and_tracks_passwords() {
    let tmp = tempdir().unwrap();
    let zip_path = tmp.path().join("cached.zip");
    {
        let f = File::create(&zip_path).unwrap();
        let mut w = ZipWriter::new(f);
        w.start_file(
            "a.txt",
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )
        .unwrap();
        w.write_all(b"first").unwrap();
        w.finish().unwrap();
    }

    let cache = ArchiveCache::new(1);
    let idx1 = cache.open_index(&zip_path, None, &no_cancel()).unwrap();
    let idx2 = cache.open_index(&zip_path, None, &no_cancel()).unwrap();
    assert!(Arc::ptr_eq(&idx1, &idx2));

    // Modify file contents and size so fingerprint changes deterministically.
    {
        let f = File::create(&zip_path).unwrap();
        let mut w = ZipWriter::new(f);
        w.start_file(
            "b.txt",
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )
        .unwrap();
        w.write_all(b"second-longer-content").unwrap();
        w.finish().unwrap();
    }
    let idx3 = cache.open_index(&zip_path, None, &no_cancel()).unwrap();
    assert!(!Arc::ptr_eq(&idx1, &idx3));
    assert!(idx3.entry(&ArchivePath::parse("b.txt").unwrap()).is_some());

    cache.set_password(&zip_path, "pw1");
    assert_eq!(cache.password(&zip_path).as_deref(), Some("pw1"));
    cache.clear_password(&zip_path);
    assert_eq!(cache.password(&zip_path), None);
    cache.set_password(&zip_path, "pw2");
    cache.clear_all_passwords();
    assert_eq!(cache.password(&zip_path), None);
}

/// Builds a minimal stored single-entry ZIP archive with raw filename bytes and
/// general-purpose bit flag 0 (UTF-8 bit 11 intentionally unset).
fn build_raw_stored_zip(name: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    let crc = crc32_ieee(data);
    let data_len = data.len() as u32;
    let name_len = name.len() as u16;

    // Local file header.
    out.write_all(b"PK\x03\x04").unwrap();
    out.write_all(&20u16.to_le_bytes()).unwrap(); // version needed
    out.write_all(&0u16.to_le_bytes()).unwrap(); // flags (UTF-8 bit 11 = 0)
    out.write_all(&0u16.to_le_bytes()).unwrap(); // method = stored
    out.write_all(&0u16.to_le_bytes()).unwrap(); // mod time
    out.write_all(&0u16.to_le_bytes()).unwrap(); // mod date
    out.write_all(&crc.to_le_bytes()).unwrap();
    out.write_all(&data_len.to_le_bytes()).unwrap();
    out.write_all(&data_len.to_le_bytes()).unwrap();
    out.write_all(&name_len.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap(); // extra len
    out.write_all(name).unwrap();
    out.write_all(data).unwrap();

    let cd_offset = out.position() as u32;
    // Central directory header.
    out.write_all(b"PK\x01\x02").unwrap();
    out.write_all(&20u16.to_le_bytes()).unwrap(); // version made by
    out.write_all(&20u16.to_le_bytes()).unwrap(); // version needed
    out.write_all(&0u16.to_le_bytes()).unwrap(); // flags
    out.write_all(&0u16.to_le_bytes()).unwrap(); // method
    out.write_all(&0u16.to_le_bytes()).unwrap(); // mod time
    out.write_all(&0u16.to_le_bytes()).unwrap(); // mod date
    out.write_all(&crc.to_le_bytes()).unwrap();
    out.write_all(&data_len.to_le_bytes()).unwrap();
    out.write_all(&data_len.to_le_bytes()).unwrap();
    out.write_all(&name_len.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap(); // extra len
    out.write_all(&0u16.to_le_bytes()).unwrap(); // comment len
    out.write_all(&0u16.to_le_bytes()).unwrap(); // disk start
    out.write_all(&0u16.to_le_bytes()).unwrap(); // int attrs
    out.write_all(&0u32.to_le_bytes()).unwrap(); // ext attrs
    out.write_all(&0u32.to_le_bytes()).unwrap(); // local header offset
    out.write_all(name).unwrap();

    let cd_size = (out.position() as u32) - cd_offset;
    // End of central directory.
    out.write_all(b"PK\x05\x06").unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.write_all(&1u16.to_le_bytes()).unwrap();
    out.write_all(&1u16.to_le_bytes()).unwrap();
    out.write_all(&cd_size.to_le_bytes()).unwrap();
    out.write_all(&cd_offset.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();

    let mut bytes = out.into_inner();
    // Sanity check reader trait isn't unused.
    let mut probe = Cursor::new(&bytes);
    let mut sig = [0u8; 4];
    probe.read_exact(&mut sig).unwrap();
    assert_eq!(&sig, b"PK\x03\x04");
    bytes.shrink_to_fit();
    bytes
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}
