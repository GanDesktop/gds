use super::*;
use clap::Parser as _;

#[test]
fn resolves_multi_uri_targets_normalizes_files_and_honors_new_window() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sub = dir.path().join("folder");
    std::fs::create_dir(&sub).expect("create subfolder");
    let file = sub.join("note.txt");
    std::fs::write(&file, "hello").expect("write file");

    let file_uri = url::Url::from_file_path(&file)
        .expect("file URI")
        .to_string();
    let args = cli::Arguments::try_parse_from([
        "gds-files",
        "--new-window",
        "--",
        "trash:///",
        &file_uri,
        sub.to_str().expect("utf8 path"),
        "recent:///",
    ])
    .expect("parse CLI args");

    let mode = Mode::resolve(args, dir.path()).expect("resolve mode");
    let Mode::Browser {
        start,
        locations,
        new_window,
    } = mode
    else {
        panic!("expected Browser mode");
    };
    assert!(new_window);
    assert_eq!(start, sub);
    assert_eq!(
        locations,
        vec![
            Location::Trash,
            Location::from(sub.as_path()),
            Location::Recent,
        ]
    );
}

#[test]
fn new_window_conflicts_with_picker_mode() {
    let err = cli::Arguments::try_parse_from(["gds-files", "--new-window", "--pick-file"])
        .expect_err("--new-window must conflict with --pick-file");
    assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
}

#[test]
fn portal_request_rejects_cli_multiple_and_returns_no_cli_picker_options() {
    let err = cli::Arguments::try_parse_from(["gds-files", "--portal-request", "--multiple"])
        .expect_err("--multiple must conflict with --portal-request");
    assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);

    let args = cli::Arguments::try_parse_from(["gds-files", "--portal-request"])
        .expect("parse --portal-request");
    assert!(args.is_picker());
    assert!(args.picker().is_none());
}
