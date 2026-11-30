use super::*;

fn staging_entries(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .expect("read dir")
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            path.file_name()?
                .to_string_lossy()
                .starts_with(".gds-template-")
                .then_some(path)
        })
        .collect()
}

#[test]
fn discover_filters_hidden_backups_and_directories_and_sorts() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("Notes.md"), "# Notes\n").expect("write md");
    fs::write(dir.path().join("alpha.txt"), "hello").expect("write txt");
    fs::write(dir.path().join(".hidden.txt"), "secret").expect("write hidden");
    fs::write(dir.path().join("Notes.md~"), "backup").expect("write backup");
    fs::create_dir(dir.path().join("Subdir")).expect("create subdir");

    let found = discover(dir.path());
    let labels: Vec<&str> = found.iter().map(|t| t.label.as_str()).collect();
    assert_eq!(labels, vec!["alpha.txt", "Notes.md"]);
}

#[test]
fn create_from_template_copies_contents_and_avoids_overwriting() {
    let dir = tempfile::tempdir().expect("tempdir");
    let tpl_dir = dir.path().join("templates");
    let work_dir = dir.path().join("work");
    fs::create_dir(&tpl_dir).expect("create templates dir");
    fs::create_dir(&work_dir).expect("create work dir");

    let tpl = tpl_dir.join("Report.md");
    fs::write(&tpl, b"# Template\n").expect("write template");

    let first = Request {
        template: tpl.clone(),
        directory: work_dir.clone(),
    }
    .execute()
    .expect("first template instantiation");
    assert_eq!(first.path, work_dir.join("Report.md"));
    assert_eq!(fs::read(&first.path).expect("read first"), b"# Template\n");
    assert!(first.snapshot.is_some());
    assert!(first.warnings.is_empty());
    assert!(staging_entries(&work_dir).is_empty());

    fs::write(&first.path, b"user edits").expect("modify first");

    let second = Request {
        template: tpl,
        directory: work_dir.clone(),
    }
    .execute()
    .expect("second template instantiation");
    assert_eq!(second.path, work_dir.join("Report (2).md"));
    assert_eq!(
        fs::read(&second.path).expect("read second"),
        b"# Template\n"
    );
    assert_eq!(fs::read(&first.path).expect("first intact"), b"user edits");
    assert!(staging_entries(&work_dir).is_empty());
}

#[test]
fn create_from_template_honors_cancellation_and_leaves_no_staging() {
    let dir = tempfile::tempdir().expect("tempdir");
    let tpl_dir = dir.path().join("templates");
    let work_dir = dir.path().join("work");
    fs::create_dir(&tpl_dir).expect("create templates dir");
    fs::create_dir(&work_dir).expect("create work dir");

    let tpl = tpl_dir.join("Large.bin");
    fs::write(&tpl, vec![b'x'; 256 * 1024]).expect("write large template");

    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = Request {
        template: tpl,
        directory: work_dir.clone(),
    }
    .execute_cancellable(&cancel)
    .expect_err("cancelled template creation must fail");
    assert!(matches!(err, Error::Cancelled));
    assert!(!work_dir.join("Large.bin").exists());
    assert!(staging_entries(&work_dir).is_empty());
}

#[cfg(unix)]
#[test]
fn create_from_template_rejects_fifo_without_blocking() {
    let dir = tempfile::tempdir().expect("tempdir");
    let tpl_dir = dir.path().join("templates");
    let work_dir = dir.path().join("work");
    fs::create_dir(&tpl_dir).expect("create templates dir");
    fs::create_dir(&work_dir).expect("create work dir");

    let fifo = tpl_dir.join("Pipe.txt");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).expect("create fifo");

    let err = Request {
        template: fifo,
        directory: work_dir.clone(),
    }
    .execute()
    .expect_err("fifo template must be rejected");
    assert!(matches!(err, Error::NotAFile { .. }));
    assert!(staging_entries(&work_dir).is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn create_from_template_preserves_tags_even_on_readonly_template() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().expect("tempdir");
    let tpl_dir = dir.path().join("templates");
    let work_dir = dir.path().join("work");
    fs::create_dir(&tpl_dir).expect("create templates dir");
    fs::create_dir(&work_dir).expect("create work dir");

    let tpl = tpl_dir.join("Tagged.md");
    fs::write(&tpl, b"tagged template").expect("write template");
    rustix::fs::setxattr(&tpl, "user.gds-test", b"1", rustix::fs::XattrFlags::empty())
        .expect("fixture filesystem must support user xattrs");
    gds::service::file_tags::write(&tpl, &["Spec".into()]).expect("tag source template");
    fs::set_permissions(&tpl, fs::Permissions::from_mode(0o444)).expect("chmod template readonly");

    let created = Request {
        template: tpl.clone(),
        directory: work_dir.clone(),
    }
    .execute()
    .expect("instantiate readonly tagged template");
    assert!(created.warnings.is_empty());
    assert_eq!(
        gds::service::file_tags::read(&created.path).expect("read copied tags"),
        vec!["Spec"]
    );
    assert_eq!(
        fs::metadata(&created.path)
            .expect("created meta")
            .permissions()
            .mode()
            & 0o777,
        0o444
    );
    assert!(staging_entries(&work_dir).is_empty());
}
