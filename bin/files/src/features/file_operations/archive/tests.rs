//! Unit and round-trip tests for archive naming, extraction planning, and job orchestration.

use std::{
    ffi::OsStr,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

use flate2::{Compression, GzBuilder};
use gds::service::{
    archive::{
        ArchiveCache, ArchivePath, CompressionLevel, ConflictPolicy, CreateOptions, Progress,
        WriteFormat,
    },
    task_manager::Supervisor,
};
use tempfile::tempdir;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use zip::{AesMode, ZipWriter, write::SimpleFileOptions};

use super::super::paste::{ConflictAction, ConflictKind, ConflictResolution};
use super::{
    ArchiveConflictPrompt, CreateOutcome, CreateRequest, ExtractDestination, ExtractOutcome,
    ExtractRequest, ExtractScope, archive_stem, default_archive_name, plan_extract_here,
    run_create, run_extract, run_extract_interactive, unique_archive_destination,
    unique_child_path,
};

fn no_cancel() -> CancellationToken {
    CancellationToken::new()
}

fn progress_channel() -> (watch::Sender<Progress>, watch::Receiver<Progress>) {
    watch::channel(Progress::default())
}

fn write_zip(path: &Path, entries: &[(&str, &[u8])], password: Option<&str>) {
    let file = File::create(path).unwrap();
    let mut writer = ZipWriter::new(file);
    for (name, data) in entries {
        let mut opts = SimpleFileOptions::default();
        if let Some(pw) = password {
            opts = opts.with_aes_encryption(AesMode::Aes256, pw);
        }
        if name.ends_with('/') {
            writer.add_directory(*name, opts).unwrap();
        } else {
            writer.start_file(*name, opts).unwrap();
            writer.write_all(data).unwrap();
        }
    }
    writer.finish().unwrap();
}

fn write_gzip_file(path: &Path, inner_name: &str, data: &[u8]) {
    let file = File::create(path).unwrap();
    let mut gz = GzBuilder::new()
        .filename(inner_name)
        .write(file, Compression::default());
    gz.write_all(data).unwrap();
    gz.finish().unwrap();
}

fn make_multi_root_source_files(root: &Path) -> Vec<PathBuf> {
    let alpha = root.join("alpha.txt");
    let beta = root.join("beta.txt");
    fs::write(&alpha, b"alpha secret").unwrap();
    fs::write(&beta, b"beta secret").unwrap();
    vec![alpha, beta]
}

#[test]
fn archive_stem_handles_compound_shorthand_simple_and_edge_names() {
    let cases = [
        ("/tmp/release.tar.gz", "release"),
        ("/tmp/backup.tar.bz2", "backup"),
        ("/tmp/src.tar.xz", "src"),
        ("/tmp/cache.tar.zst", "cache"),
        ("/tmp/RELEASE.TAR.ZST", "RELEASE"),
        ("/tmp/a.tgz", "a"),
        ("/tmp/b.tbz2", "b"),
        ("/tmp/c.tbz", "c"),
        ("/tmp/d.txz", "d"),
        ("/tmp/e.tzst", "e"),
        ("/tmp/notes.zip", "notes"),
        ("/tmp/data.7z", "data"),
        ("/tmp/bundle.tar", "bundle"),
        ("/tmp/server.log.gz", "server.log"),
        ("/tmp/dump.bz2", "dump"),
        ("/tmp/kernel.xz", "kernel"),
        ("/tmp/stream.zst", "stream"),
        ("/tmp/plain", "plain"),
        ("/tmp/report.pdf", "report.pdf"),
        ("/tmp/.tar.gz", ".tar.gz"),
    ];
    for (input, expected) in cases {
        assert_eq!(
            archive_stem(Path::new(input)),
            OsStr::new(expected),
            "input: {input}"
        );
    }
}

#[test]
fn default_archive_name_covers_single_file_dir_compound_and_multi_sources() {
    let tmp = tempdir().unwrap();

    let report = tmp.path().join("report.pdf");
    fs::write(&report, b"pdf").unwrap();
    assert_eq!(
        default_archive_name(std::slice::from_ref(&report), WriteFormat::Zip),
        OsStr::new("report.zip")
    );

    let tarball = tmp.path().join("backup.tar.gz");
    fs::write(&tarball, b"gz").unwrap();
    assert_eq!(
        default_archive_name(std::slice::from_ref(&tarball), WriteFormat::TarZst),
        OsStr::new("backup.tar.zst")
    );

    let project_dir = tmp.path().join("project");
    fs::create_dir(&project_dir).unwrap();
    assert_eq!(
        default_archive_name(std::slice::from_ref(&project_dir), WriteFormat::TarZst),
        OsStr::new("project.tar.zst")
    );

    let dotted_dir = tmp.path().join("v1.2");
    fs::create_dir(&dotted_dir).unwrap();
    assert_eq!(
        default_archive_name(std::slice::from_ref(&dotted_dir), WriteFormat::Zip),
        OsStr::new("v1.2.zip")
    );

    let photos = tmp.path().join("photos");
    let sub = photos.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let img1 = photos.join("a.jpg");
    let img2 = sub.join("b.jpg");
    fs::write(&img1, b"1").unwrap();
    fs::write(&img2, b"2").unwrap();
    assert_eq!(
        default_archive_name(&[img1.clone(), photos.join("c.jpg")], WriteFormat::Zip),
        OsStr::new("photos.zip")
    );
    assert_eq!(
        default_archive_name(&[img1, img2], WriteFormat::TarGz),
        OsStr::new("photos.tar.gz")
    );

    assert_eq!(
        default_archive_name(&[], WriteFormat::Zip),
        OsStr::new("archive.zip")
    );
    assert_eq!(
        default_archive_name(
            &[PathBuf::from("/a.txt"), PathBuf::from("/b.txt")],
            WriteFormat::SevenZ
        ),
        OsStr::new("archive.7z")
    );
}

#[cfg(unix)]
#[test]
fn unique_paths_preserve_compound_ext_and_respect_dangling_symlinks() {
    use std::os::unix::fs::symlink;

    let tmp = tempdir().unwrap();

    // Plain folder collision + dangling symlink.
    assert_eq!(
        unique_child_path(tmp.path(), OsStr::new("bundle")),
        tmp.path().join("bundle")
    );
    fs::create_dir(tmp.path().join("bundle")).unwrap();
    assert_eq!(
        unique_child_path(tmp.path(), OsStr::new("bundle")),
        tmp.path().join("bundle (2)")
    );
    symlink(
        tmp.path().join("missing-target"),
        tmp.path().join("bundle (2)"),
    )
    .unwrap();
    assert_eq!(
        unique_child_path(tmp.path(), OsStr::new("bundle")),
        tmp.path().join("bundle (3)")
    );

    // Compound .tar.gz collision numbering + dangling symlink.
    assert_eq!(
        unique_archive_destination(tmp.path(), OsStr::new("backup.tar.gz")),
        tmp.path().join("backup.tar.gz")
    );
    fs::write(tmp.path().join("backup.tar.gz"), b"1").unwrap();
    assert_eq!(
        unique_archive_destination(tmp.path(), OsStr::new("backup.tar.gz")),
        tmp.path().join("backup (2).tar.gz")
    );
    symlink(
        tmp.path().join("gone.tar.gz"),
        tmp.path().join("backup (2).tar.gz"),
    )
    .unwrap();
    assert_eq!(
        unique_archive_destination(tmp.path(), OsStr::new("backup.tar.gz")),
        tmp.path().join("backup (3).tar.gz")
    );
}

#[test]
fn plan_extract_here_applies_smart_subfolder_rules() {
    let tmp = tempdir().unwrap();
    let cache = ArchiveCache::default();

    // 1. Single root folder -> extract directly into parent_dir.
    let single_dir_zip = tmp.path().join("wrapped.zip");
    write_zip(
        &single_dir_zip,
        &[
            ("project/", b""),
            ("project/readme.md", b"hi"),
            ("project/sub/item.txt", b"ok"),
        ],
        None,
    );
    let idx = cache
        .open_index(&single_dir_zip, None, &no_cancel())
        .unwrap();
    let plan = plan_extract_here(&idx, tmp.path());
    assert!(!plan.create_subfolder);
    assert_eq!(plan.target_dir, tmp.path());
    assert_eq!(plan.expected_reveal_names, vec!["project"]);

    // 2. Single-file .gz -> extract directly into parent_dir.
    let single_gz = tmp.path().join("server.log.gz");
    write_gzip_file(&single_gz, "server.log", b"log line");
    let gz_idx = cache.open_index(&single_gz, None, &no_cancel()).unwrap();
    let gz_plan = plan_extract_here(&gz_idx, tmp.path());
    assert!(!gz_plan.create_subfolder);
    assert_eq!(gz_plan.target_dir, tmp.path());
    assert_eq!(gz_plan.expected_reveal_names, vec!["server.log"]);

    // 3. Multi-root zip -> auto-create subfolder with collision numbering.
    let multi_zip = tmp.path().join("loose.zip");
    write_zip(&multi_zip, &[("a.txt", b"a"), ("b.txt", b"b")], None);
    let multi_idx = cache.open_index(&multi_zip, None, &no_cancel()).unwrap();
    let multi_plan = plan_extract_here(&multi_idx, tmp.path());
    assert!(multi_plan.create_subfolder);
    assert_eq!(multi_plan.target_dir, tmp.path().join("loose"));
    assert_eq!(multi_plan.expected_reveal_names, vec!["loose"]);

    fs::create_dir(tmp.path().join("loose")).unwrap();
    let collided_plan = plan_extract_here(&multi_idx, tmp.path());
    assert!(collided_plan.create_subfolder);
    assert_eq!(collided_plan.target_dir, tmp.path().join("loose (2)"));
    assert_eq!(collided_plan.expected_reveal_names, vec!["loose (2)"]);
}

#[test]
fn run_extract_handles_here_directory_selected_strip_prefix() {
    let tmp = tempdir().unwrap();
    let cache = ArchiveCache::default();
    let supervisor = Supervisor::new(false).unwrap();
    let scope = supervisor.scope();

    let single_zip = tmp.path().join("single.zip");
    write_zip(
        &single_zip,
        &[("pkg/a.txt", b"hello"), ("pkg/sub/b.txt", b"world")],
        None,
    );
    let multi_zip = tmp.path().join("bundle.zip");
    write_zip(
        &multi_zip,
        &[("a/b/file.txt", b"stripped"), ("other.txt", b"ignored")],
        None,
    );
    let dest_dir = tmp.path().join("selected-dest");
    fs::create_dir(&dest_dir).unwrap();

    supervisor
        .block_on(async {
            let (tx, _rx) = progress_channel();
            let here_single = run_extract(
                scope.clone(),
                cache.clone(),
                ExtractRequest {
                    archive_path: single_zip,
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Here,
                    password: None,
                    conflict: ConflictPolicy::Overwrite,
                },
                no_cancel(),
                tx,
            )
            .await;
            let ExtractOutcome::Completed(done) = here_single else {
                panic!("expected Completed, got {here_single:?}");
            };
            assert!(!done.created_subfolder);
            assert_eq!(done.destination_dir, tmp.path());
            assert_eq!(done.reveal_paths, vec![tmp.path().join("pkg")]);
            assert_eq!(fs::read(tmp.path().join("pkg/a.txt")).unwrap(), b"hello");

            let (tx, _rx) = progress_channel();
            let here_multi = run_extract(
                scope.clone(),
                cache.clone(),
                ExtractRequest {
                    archive_path: multi_zip.clone(),
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Here,
                    password: None,
                    conflict: ConflictPolicy::Overwrite,
                },
                no_cancel(),
                tx,
            )
            .await;
            let ExtractOutcome::Completed(done) = here_multi else {
                panic!("expected Completed, got {here_multi:?}");
            };
            assert!(done.created_subfolder);
            assert_eq!(done.destination_dir, tmp.path().join("bundle"));
            assert_eq!(done.reveal_paths, vec![tmp.path().join("bundle")]);
            assert_eq!(
                fs::read(tmp.path().join("bundle/other.txt")).unwrap(),
                b"ignored"
            );

            let (tx, _rx) = progress_channel();
            let selected = run_extract(
                scope.clone(),
                cache.clone(),
                ExtractRequest {
                    archive_path: multi_zip.clone(),
                    scope: ExtractScope::Selected {
                        entries: vec![ArchivePath::parse("a/b/file.txt").unwrap()],
                        strip_prefix: Some(ArchivePath::parse("a/b").unwrap()),
                    },
                    destination: ExtractDestination::Directory(dest_dir.clone()),
                    password: None,
                    conflict: ConflictPolicy::Overwrite,
                },
                no_cancel(),
                tx,
            )
            .await;
            let ExtractOutcome::Completed(done) = selected else {
                panic!("expected Completed, got {selected:?}");
            };
            assert!(!done.created_subfolder);
            assert_eq!(done.reveal_paths, vec![dest_dir.join("file.txt")]);
            assert_eq!(fs::read(dest_dir.join("file.txt")).unwrap(), b"stripped");
            assert!(!dest_dir.join("other.txt").exists());

            // Missing destination directory is rejected.
            let (tx, _rx) = progress_channel();
            let missing = run_extract(
                scope,
                cache,
                ExtractRequest {
                    archive_path: multi_zip,
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Directory(tmp.path().join("does-not-exist")),
                    password: None,
                    conflict: ConflictPolicy::Overwrite,
                },
                no_cancel(),
                tx,
            )
            .await;
            assert!(matches!(missing, ExtractOutcome::Failed(_)));
        })
        .unwrap();
    supervisor.shutdown();
}

#[test]
fn run_extract_handles_encrypted_zip_and_7z_and_cleans_empty_subfolder() {
    let tmp = tempdir().unwrap();
    let cache = ArchiveCache::default();
    let supervisor = Supervisor::new(false).unwrap();
    let scope = supervisor.scope();

    // Multi-root encrypted ZIP.
    let zip_dir = tmp.path().join("zip-case");
    fs::create_dir(&zip_dir).unwrap();
    let enc_zip = zip_dir.join("secret.zip");
    write_zip(
        &enc_zip,
        &[("one.txt", b"first"), ("two.txt", b"second")],
        Some("hunter2"),
    );

    let src_dir = tmp.path().join("src7z");
    fs::create_dir(&src_dir).unwrap();
    let sources = make_multi_root_source_files(&src_dir);
    let sevenz_dir = tmp.path().join("sevenz-case");
    fs::create_dir(&sevenz_dir).unwrap();
    let enc_7z = sevenz_dir.join("locked.7z");

    supervisor
        .block_on(async {
            let (tx, _rx) = progress_channel();
            let missing_pw = run_extract(
                scope.clone(),
                cache.clone(),
                ExtractRequest {
                    archive_path: enc_zip.clone(),
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Here,
                    password: None,
                    conflict: ConflictPolicy::Overwrite,
                },
                no_cancel(),
                tx,
            )
            .await;
            assert_eq!(missing_pw, ExtractOutcome::PasswordRequired);
            assert!(!zip_dir.join("secret").exists());

            let (tx, _rx) = progress_channel();
            let wrong_pw = run_extract(
                scope.clone(),
                cache.clone(),
                ExtractRequest {
                    archive_path: enc_zip.clone(),
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Here,
                    password: Some("nope".to_owned()),
                    conflict: ConflictPolicy::Overwrite,
                },
                no_cancel(),
                tx,
            )
            .await;
            assert_eq!(wrong_pw, ExtractOutcome::WrongPassword);
            assert!(!zip_dir.join("secret").exists());

            cache.set_password(&enc_zip, "hunter2");
            let (tx, _rx) = progress_channel();
            let ok_zip = run_extract(
                scope.clone(),
                cache.clone(),
                ExtractRequest {
                    archive_path: enc_zip,
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Here,
                    password: None,
                    conflict: ConflictPolicy::Overwrite,
                },
                no_cancel(),
                tx,
            )
            .await;
            let ExtractOutcome::Completed(done) = ok_zip else {
                panic!("expected Completed, got {ok_zip:?}");
            };
            assert!(done.created_subfolder);
            assert_eq!(fs::read(zip_dir.join("secret/one.txt")).unwrap(), b"first");
            assert_eq!(fs::read(zip_dir.join("secret/two.txt")).unwrap(), b"second");

            // Multi-root encrypted 7z with encrypted headers.
            let (tx, _rx) = progress_channel();
            let created = run_create(
                scope.clone(),
                CreateRequest {
                    sources,
                    destination: enc_7z.clone(),
                    options: CreateOptions {
                        format: WriteFormat::SevenZ,
                        level: CompressionLevel::Fast,
                        password: Some("vault-pass".to_owned()),
                        encrypt_filenames: true,
                    },
                },
                no_cancel(),
                tx,
            )
            .await;
            assert!(matches!(created, CreateOutcome::Completed(_)));

            let (tx, _rx) = progress_channel();
            let missing_7z = run_extract(
                scope.clone(),
                cache.clone(),
                ExtractRequest {
                    archive_path: enc_7z.clone(),
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Here,
                    password: None,
                    conflict: ConflictPolicy::Overwrite,
                },
                no_cancel(),
                tx,
            )
            .await;
            assert_eq!(missing_7z, ExtractOutcome::PasswordRequired);
            assert!(!sevenz_dir.join("locked").exists());

            let (tx, _rx) = progress_channel();
            let wrong_7z = run_extract(
                scope.clone(),
                cache.clone(),
                ExtractRequest {
                    archive_path: enc_7z.clone(),
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Here,
                    password: Some("wrong".to_owned()),
                    conflict: ConflictPolicy::Overwrite,
                },
                no_cancel(),
                tx,
            )
            .await;
            assert_eq!(wrong_7z, ExtractOutcome::WrongPassword);
            assert!(!sevenz_dir.join("locked").exists());

            let (tx, _rx) = progress_channel();
            let ok_7z = run_extract(
                scope,
                cache,
                ExtractRequest {
                    archive_path: enc_7z,
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Here,
                    password: Some("vault-pass".to_owned()),
                    conflict: ConflictPolicy::Overwrite,
                },
                no_cancel(),
                tx,
            )
            .await;
            let ExtractOutcome::Completed(done) = ok_7z else {
                panic!("expected Completed, got {ok_7z:?}");
            };
            assert!(done.created_subfolder);
            assert_eq!(
                fs::read(sevenz_dir.join("locked/alpha.txt")).unwrap(),
                b"alpha secret"
            );
            assert_eq!(
                fs::read(sevenz_dir.join("locked/beta.txt")).unwrap(),
                b"beta secret"
            );
        })
        .unwrap();
    supervisor.shutdown();
}

#[test]
fn run_create_round_trips_all_required_formats_and_validates_inputs() {
    let tmp = tempdir().unwrap();
    let cache = ArchiveCache::default();
    let supervisor = Supervisor::new(false).unwrap();
    let scope = supervisor.scope();

    let src_root = tmp.path().join("project");
    fs::create_dir_all(src_root.join("nested")).unwrap();
    fs::write(src_root.join("root.txt"), b"hello root").unwrap();
    fs::write(src_root.join("nested/data.bin"), vec![0x5Au8; 2048]).unwrap();

    supervisor
        .block_on(async {
            // Empty sources rejected without creating destination parent.
            let missing_parent = tmp.path().join("never-created");
            let (tx, _rx) = progress_channel();
            let empty_err = run_create(
                scope.clone(),
                CreateRequest {
                    sources: Vec::new(),
                    destination: missing_parent.join("empty.zip"),
                    options: CreateOptions::default(),
                },
                no_cancel(),
                tx,
            )
            .await;
            assert!(matches!(empty_err, CreateOutcome::Failed(_)));
            assert!(!missing_parent.exists());

            let cases = [
                (
                    "plain.zip",
                    CreateOptions {
                        format: WriteFormat::Zip,
                        level: CompressionLevel::Fast,
                        password: None,
                        encrypt_filenames: false,
                    },
                ),
                (
                    "aes.zip",
                    CreateOptions {
                        format: WriteFormat::Zip,
                        level: CompressionLevel::Fast,
                        password: Some("zip-secret".to_owned()),
                        encrypt_filenames: false,
                    },
                ),
                (
                    "pack.tar.zst",
                    CreateOptions {
                        format: WriteFormat::TarZst,
                        level: CompressionLevel::Fast,
                        password: None,
                        encrypt_filenames: false,
                    },
                ),
                (
                    "pack.tar.gz",
                    CreateOptions {
                        format: WriteFormat::TarGz,
                        level: CompressionLevel::Fast,
                        password: None,
                        encrypt_filenames: false,
                    },
                ),
                (
                    "pack.tar.xz",
                    CreateOptions {
                        format: WriteFormat::TarXz,
                        level: CompressionLevel::Fast,
                        password: None,
                        encrypt_filenames: false,
                    },
                ),
                (
                    "encrypted.7z",
                    CreateOptions {
                        format: WriteFormat::SevenZ,
                        level: CompressionLevel::Fast,
                        password: Some("7z-secret".to_owned()),
                        encrypt_filenames: true,
                    },
                ),
            ];

            for (idx, (filename, options)) in cases.into_iter().enumerate() {
                let out_parent = tmp.path().join(format!("out-{idx}/nested"));
                let archive_path = out_parent.join(filename);
                let password = options.password.clone();

                let (tx, rx) = progress_channel();
                let created = run_create(
                    scope.clone(),
                    CreateRequest {
                        sources: vec![src_root.clone()],
                        destination: archive_path.clone(),
                        options,
                    },
                    no_cancel(),
                    tx,
                )
                .await;
                let CreateOutcome::Completed(report) = created else {
                    panic!("format {filename} failed: {created:?}");
                };
                assert_eq!(report.destination, archive_path);
                assert!(report.entries_written >= 4);
                assert!(rx.borrow().entries_done >= 4);

                let extract_dir = tmp.path().join(format!("extract-{idx}"));
                fs::create_dir(&extract_dir).unwrap();
                let (tx, _rx) = progress_channel();
                let extracted = run_extract(
                    scope.clone(),
                    cache.clone(),
                    ExtractRequest {
                        archive_path,
                        scope: ExtractScope::All,
                        destination: ExtractDestination::Directory(extract_dir.clone()),
                        password,
                        conflict: ConflictPolicy::Overwrite,
                    },
                    no_cancel(),
                    tx,
                )
                .await;
                let ExtractOutcome::Completed(done) = extracted else {
                    panic!("extract {filename} failed: {extracted:?}");
                };
                assert_eq!(done.reveal_paths, vec![extract_dir.join("project")]);
                assert_eq!(
                    fs::read(extract_dir.join("project/root.txt")).unwrap(),
                    b"hello root"
                );
                assert_eq!(
                    fs::read(extract_dir.join("project/nested/data.bin")).unwrap(),
                    vec![0x5Au8; 2048]
                );
            }
        })
        .unwrap();
    supervisor.shutdown();
}

#[test]
fn run_create_cancellation_leaves_no_temp_files() {
    let tmp = tempdir().unwrap();
    let supervisor = Supervisor::new(false).unwrap();
    let scope = supervisor.scope();

    let src = tmp.path().join("payload.bin");
    fs::write(&src, vec![0x33u8; 256 * 1024]).unwrap();

    let out_dir = tmp.path().join("cancelled-out");
    fs::create_dir(&out_dir).unwrap();
    let dest = out_dir.join("aborted.tar.gz");

    let cancel = CancellationToken::new();
    cancel.cancel();
    supervisor
        .block_on(async {
            let (tx, _rx) = progress_channel();
            let outcome = run_create(
                scope,
                CreateRequest {
                    sources: vec![src],
                    destination: dest.clone(),
                    options: CreateOptions {
                        format: WriteFormat::TarGz,
                        level: CompressionLevel::Fast,
                        password: None,
                        encrypt_filenames: false,
                    },
                },
                cancel,
                tx,
            )
            .await;
            assert_eq!(outcome, CreateOutcome::Cancelled);
        })
        .unwrap();
    supervisor.shutdown();
    assert!(!dest.exists());
    assert_eq!(fs::read_dir(&out_dir).unwrap().count(), 0);
}

#[test]
fn request_debug_redacts_passwords_and_nested_self_dest_creates_no_dir() {
    let extract_req = ExtractRequest {
        archive_path: PathBuf::from("/tmp/secret.7z"),
        scope: ExtractScope::All,
        destination: ExtractDestination::Here,
        password: Some("top-secret-pw".to_owned()),
        conflict: ConflictPolicy::Overwrite,
    };
    let extract_dbg = format!("{extract_req:?}");
    assert!(!extract_dbg.contains("top-secret-pw"));
    assert!(extract_dbg.contains("[REDACTED]"));

    let create_req = CreateRequest {
        sources: vec![PathBuf::from("/tmp/src")],
        destination: PathBuf::from("/tmp/out.zip"),
        options: CreateOptions {
            password: Some("other-secret-pw".to_owned()),
            ..CreateOptions::default()
        },
    };
    let create_dbg = format!("{create_req:?}");
    assert!(!create_dbg.contains("other-secret-pw"));
    assert!(create_dbg.contains("[REDACTED]"));

    let tmp = tempdir().unwrap();
    let src_dir = tmp.path().join("src_dir");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(src_dir.join("file.txt"), b"data").unwrap();
    let nested_inside = src_dir.join("new_sub");
    let supervisor = Supervisor::new(false).unwrap();
    let scope = supervisor.scope();
    supervisor
        .block_on(async {
            let (tx, _rx) = progress_channel();
            let outcome = run_create(
                scope,
                CreateRequest {
                    sources: vec![src_dir.clone()],
                    destination: nested_inside.join("out.zip"),
                    options: CreateOptions::default(),
                },
                no_cancel(),
                tx,
            )
            .await;
            assert!(matches!(outcome, CreateOutcome::Failed(_)));
        })
        .unwrap();
    supervisor.shutdown();
    assert!(!nested_inside.exists());
}

#[test]
fn run_extract_interactive_applies_batch_policies_metadata_and_tar_streaming() {
    let tmp = tempdir().unwrap();
    let supervisor = Supervisor::new(false).unwrap();
    let scope = supervisor.scope();
    let cache = ArchiveCache::default();

    let zip_path = tmp.path().join("batch.zip");
    write_zip(
        &zip_path,
        &[
            ("d1/", b""),
            ("d1/f.txt", b"d1-new"),
            ("d2/", b""),
            ("d2/f.txt", b"d2-new"),
            ("r1.txt", b"new-r1"),
            ("r2.txt", b"new-r2"),
            ("s1.tar.gz", b"new-s1"),
            ("s2.tar.gz", b"new-s2"),
        ],
        None,
    );

    let dest = tmp.path().join("dest");
    fs::create_dir_all(dest.join("d1")).unwrap();
    fs::create_dir_all(dest.join("d2")).unwrap();
    fs::write(dest.join("d1/f.txt"), b"d1-old").unwrap();
    fs::write(dest.join("d2/f.txt"), b"d2-old").unwrap();
    fs::write(dest.join("r1.txt"), b"old-r1").unwrap();
    fs::write(dest.join("r2.txt"), b"old-r2").unwrap();
    fs::write(dest.join("s1.tar.gz"), b"old-s1").unwrap();
    fs::write(dest.join("s2.tar.gz"), b"old-s2").unwrap();

    supervisor
        .block_on(async {
            // 1. Apply-to-all Merge on dirs + Apply-to-all Replace on files.
            let (conflict_tx, mut conflict_rx) = tokio::sync::mpsc::unbounded_channel();
            let (prog_tx, _prog_rx) = progress_channel();
            let driver = scope.spawn_named("test conflict driver", async move {
                let mut seen = Vec::new();
                while let Some(ArchiveConflictPrompt { conflict, reply }) = conflict_rx.recv().await
                {
                    let name = conflict.task.target_name.to_string_lossy().into_owned();
                    seen.push((conflict.kind, name.clone(), conflict.relative_dir.clone()));
                    let resolution = match (conflict.kind, name.as_str()) {
                        (ConflictKind::DirectoryIntoDirectory, "d1") => ConflictResolution {
                            action: ConflictAction::Merge,
                            apply_to_all: true,
                        },
                        (ConflictKind::FileIntoFile, "f.txt") => {
                            assert_eq!(conflict.source.size, Some(6));
                            assert!(conflict.has_more_conflicts_possible);
                            assert!(conflict.occupied_names.contains(OsStr::new("f.txt")));
                            ConflictResolution {
                                action: ConflictAction::Replace,
                                apply_to_all: true,
                            }
                        }
                        (ConflictKind::FileIntoFile, "s1.tar.gz") => {
                            assert_eq!(conflict.suggestion, OsStr::new("s1 (2).tar.gz"));
                            ConflictResolution {
                                action: ConflictAction::Rename(conflict.suggestion),
                                apply_to_all: true,
                            }
                        }
                        other => panic!("unexpected conflict prompt: {other:?}"),
                    };
                    let _ = reply.send(Some(resolution));
                }
                seen
            });
            let outcome = run_extract_interactive(
                scope.clone(),
                cache.clone(),
                ExtractRequest {
                    archive_path: zip_path.clone(),
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Directory(dest.clone()),
                    password: None,
                    conflict: ConflictPolicy::Fail,
                },
                no_cancel(),
                prog_tx,
                Some(conflict_tx),
            )
            .await;
            let seen = driver.await.unwrap();
            assert!(matches!(outcome, ExtractOutcome::Completed(_)));
            // Only d1, d1/f.txt prompt! d2 auto-merges, and d2/f.txt, r1, r2 auto-replace!
            assert_eq!(
                seen,
                vec![
                    (ConflictKind::DirectoryIntoDirectory, "d1".to_owned(), None),
                    (
                        ConflictKind::FileIntoFile,
                        "f.txt".to_owned(),
                        Some(PathBuf::from("d1"))
                    ),
                ]
            );
            assert_eq!(fs::read(dest.join("d1/f.txt")).unwrap(), b"d1-new");
            assert_eq!(fs::read(dest.join("d2/f.txt")).unwrap(), b"d2-new");
            assert_eq!(fs::read(dest.join("r1.txt")).unwrap(), b"new-r1");
            assert_eq!(fs::read(dest.join("r2.txt")).unwrap(), b"new-r2");

            // 2. Apply-to-all AutoRename on compound .tar.gz + Apply-to-all Skip on dirs.
            let dest2 = tmp.path().join("dest2");
            fs::create_dir_all(dest2.join("d1")).unwrap();
            fs::create_dir_all(dest2.join("d2")).unwrap();
            fs::write(dest2.join("r1.txt"), b"old-r1").unwrap();
            fs::write(dest2.join("r2.txt"), b"old-r2").unwrap();
            fs::write(dest2.join("s1.tar.gz"), b"old-s1").unwrap();
            fs::write(dest2.join("s2.tar.gz"), b"old-s2").unwrap();

            let (conflict_tx, mut conflict_rx) = tokio::sync::mpsc::unbounded_channel();
            let (prog_tx, _prog_rx) = progress_channel();
            let driver = scope.spawn_named("test skip+autorename driver", async move {
                let mut seen = Vec::new();
                while let Some(ArchiveConflictPrompt { conflict, reply }) = conflict_rx.recv().await
                {
                    let name = conflict.task.target_name.to_string_lossy().into_owned();
                    seen.push((conflict.kind, name.clone()));
                    let resolution = match conflict.kind {
                        ConflictKind::DirectoryIntoDirectory => ConflictResolution {
                            action: ConflictAction::Skip,
                            apply_to_all: true,
                        },
                        ConflictKind::FileIntoFile => ConflictResolution {
                            action: ConflictAction::Rename(conflict.suggestion),
                            apply_to_all: true,
                        },
                        other => panic!("unexpected kind: {other:?}"),
                    };
                    let _ = reply.send(Some(resolution));
                }
                seen
            });
            let outcome = run_extract_interactive(
                scope.clone(),
                cache.clone(),
                ExtractRequest {
                    archive_path: zip_path.clone(),
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Directory(dest2.clone()),
                    password: None,
                    conflict: ConflictPolicy::Fail,
                },
                no_cancel(),
                prog_tx,
                Some(conflict_tx),
            )
            .await;
            let seen = driver.await.unwrap();
            assert!(matches!(outcome, ExtractOutcome::Completed(_)));
            assert_eq!(
                seen,
                vec![
                    (ConflictKind::DirectoryIntoDirectory, "d1".to_owned()),
                    (ConflictKind::FileIntoFile, "r1.txt".to_owned()),
                ]
            );
            assert!(!dest2.join("d1/f.txt").exists());
            assert!(!dest2.join("d2/f.txt").exists());
            assert_eq!(fs::read(dest2.join("r1.txt")).unwrap(), b"old-r1");
            assert_eq!(fs::read(dest2.join("r1 (1).txt")).unwrap(), b"new-r1");
            assert_eq!(fs::read(dest2.join("r2 (1).txt")).unwrap(), b"new-r2");
            assert_eq!(fs::read(dest2.join("s1 (1).tar.gz")).unwrap(), b"new-s1");
            assert_eq!(fs::read(dest2.join("s2 (1).tar.gz")).unwrap(), b"new-s2");

            // 3. Streaming .tar.gz sets `has_more_conflicts_possible == true`, and None aborts cleanly.
            let tar_src = tmp.path().join("only.txt");
            fs::write(&tar_src, b"tar-new").unwrap();
            let tar_gz = tmp.path().join("stream.tar.gz");
            let (prog_tx, _prog_rx) = progress_channel();
            assert!(matches!(
                run_create(
                    scope.clone(),
                    CreateRequest {
                        sources: vec![tar_src],
                        destination: tar_gz.clone(),
                        options: CreateOptions {
                            format: WriteFormat::TarGz,
                            level: CompressionLevel::Fast,
                            password: None,
                            encrypt_filenames: false,
                        },
                    },
                    no_cancel(),
                    prog_tx,
                )
                .await,
                CreateOutcome::Completed(_)
            ));
            let tar_dest = tmp.path().join("tar-dest");
            fs::create_dir_all(&tar_dest).unwrap();
            fs::write(tar_dest.join("only.txt"), b"tar-old").unwrap();

            let (conflict_tx, mut conflict_rx) = tokio::sync::mpsc::unbounded_channel();
            let (prog_tx, _prog_rx) = progress_channel();
            let driver = scope.spawn_named("test tar abort driver", async move {
                let prompt: ArchiveConflictPrompt =
                    conflict_rx.recv().await.expect("tar conflict prompt");
                assert!(prompt.conflict.has_more_conflicts_possible);
                let _ = prompt.reply.send(None);
            });
            let outcome = run_extract_interactive(
                scope,
                cache,
                ExtractRequest {
                    archive_path: tar_gz,
                    scope: ExtractScope::All,
                    destination: ExtractDestination::Directory(tar_dest.clone()),
                    password: None,
                    conflict: ConflictPolicy::Overwrite,
                },
                no_cancel(),
                prog_tx,
                Some(conflict_tx),
            )
            .await;
            driver.await.unwrap();
            assert_eq!(outcome, ExtractOutcome::Cancelled);
            assert_eq!(fs::read(tar_dest.join("only.txt")).unwrap(), b"tar-old");
        })
        .unwrap();
    supervisor.shutdown();
}
