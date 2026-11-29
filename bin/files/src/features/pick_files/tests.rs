use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

use gds::service::desktop::protocol::chooser::{Choice, Mode, Request};

use super::{
    AcceptPlan, ActivatedFile, ActivatedPath, Filter, Options, Outcome, SaveDecision, Session,
    inspect_activated_path, prepare_save_targets, targets,
};

#[test]
fn portal_result_assembles_paths_filter_read_only_and_choices() {
    let request = Request {
        app_id: String::new(),
        parent_window: String::new(),
        title: String::from("Choose"),
        accept_label: None,
        modal: true,
        current_folder: None,
        current_file: None,
        filters: Vec::new(),
        current_filter: None,
        choices: vec![Choice {
            id: String::from("encoding"),
            label: String::from("Encoding"),
            options: vec![(String::from("utf8"), String::from("UTF-8"))],
            selected: String::from("utf8"),
        }],
        mode: Mode::Open {
            multiple: false,
            directory: false,
        },
    };
    let options = Options::from_request(request).expect("build portal options");
    let mut session = Session::new(options);
    session.set_read_only(true);

    let path = PathBuf::from("/tmp/example.txt");
    let result = session.portal_result(std::slice::from_ref(&path));
    assert_eq!(result.paths, vec![OsString::from("/tmp/example.txt")]);
    assert_eq!(result.filter_index, 0);
    assert!(result.read_only);
    assert_eq!(
        result.choices,
        vec![(String::from("encoding"), String::from("utf8"))]
    );
}

#[test]
fn selection_check_validates_files_and_filters_off_ui_thread() {
    let temp = tempfile::tempdir().expect("create temp directory");
    let rust_file = temp.path().join("main.rs");
    let text_file = temp.path().join("notes.txt");
    fs::write(&rust_file, b"fn main() {}").expect("write rust file");
    fs::write(&text_file, b"notes").expect("write text file");

    let filter = Filter::from_spec("Rust:*.rs").expect("parse filter");
    let options = Options::new(vec![filter], false);
    let session = Session::new(options);
    let check = session.selection_check(Vec::new());

    assert_eq!(check.validate(&[rust_file]), Ok(()));
    let mismatch = check
        .validate(&[text_file])
        .expect_err("reject non-matching file");
    assert_eq!(mismatch.message_id, "picker-filter-mismatch");
}

#[test]
fn prepare_save_targets_detects_occupied_and_allocates_unique_names() {
    let temp = tempfile::tempdir().expect("create temp directory");
    let existing = temp.path().join("report.txt");
    fs::write(&existing, b"existing").expect("write existing file");

    let single_save = Mode::Save {
        name: OsString::from("report.txt"),
    };
    let decision = prepare_save_targets(&single_save, vec![existing.clone()])
        .expect("prepare single save target");
    assert_eq!(decision, SaveDecision::ConfirmOverwrite(vec![existing]));

    let multi_save = Mode::SaveFiles {
        names: vec![OsString::from("report.txt"), OsString::from("summary.txt")],
    };
    let multi_decision =
        prepare_save_targets(&multi_save, vec![temp.path().to_path_buf()]).expect("prepare multi");
    assert_eq!(
        multi_decision,
        SaveDecision::Ready(vec![
            temp.path().join("report (1).txt"),
            temp.path().join("summary.txt"),
        ])
    );
}

#[test]
fn inspect_activated_path_distinguishes_files_and_directories() {
    let temp = tempfile::tempdir().expect("create temp directory");
    let file = temp.path().join("item.txt");
    fs::write(&file, b"data").expect("write file");

    assert_eq!(
        inspect_activated_path(temp.path()),
        Ok(ActivatedPath::Directory)
    );
    assert_eq!(inspect_activated_path(&file), Ok(ActivatedPath::File));
    assert!(targets::occupied(&file).expect("check occupied"));
}

#[test]
fn session_outcome_isolates_confirmation_cancellation_and_output_failure() {
    let temp = tempfile::tempdir().expect("create temp directory");
    let file = temp.path().join("picked.txt");
    fs::write(&file, b"data").expect("write file");

    let mut default_options = Options::default();
    let default_slot = default_options.bind_outcome();
    let default_session = Session::new(default_options);
    assert_eq!(default_session.outcome(), Outcome::Cancelled);
    assert_eq!(default_slot.get(), Outcome::Cancelled);

    let mut confirmed_options = Options::default();
    let confirmed_slot = confirmed_options.bind_outcome();
    let mut confirmed_session = Session::new(confirmed_options);
    let mut output = Vec::new();
    confirmed_session
        .complete_to(&mut output, std::slice::from_ref(&file))
        .expect("emit confirmed selection");
    assert_eq!(confirmed_session.outcome(), Outcome::Confirmed);
    assert_eq!(confirmed_slot.get(), Outcome::Confirmed);
    assert!(!confirmed_session.cancel());
    assert_eq!(confirmed_slot.get(), Outcome::Confirmed);

    let mut failed_options = Options::default();
    let failed_slot = failed_options.bind_outcome();
    let mut failed_session = Session::new(failed_options);
    let mut tiny_buffer = [0u8; 4];
    failed_session
        .complete_to(&mut tiny_buffer[..], std::slice::from_ref(&file))
        .expect_err("short output buffer must fail");
    assert_eq!(failed_session.outcome(), Outcome::Failed);
    assert_eq!(failed_slot.get(), Outcome::Failed);
    assert!(!failed_session.cancel());
    assert_eq!(failed_slot.get(), Outcome::Failed);
}

#[test]
fn portal_mime_filters_use_shared_database_for_detected_and_filename_paths() {
    use gds::service::desktop::protocol::chooser::{Filter as PortalFilter, Pattern};

    let request = Request {
        app_id: String::new(),
        parent_window: String::new(),
        title: String::from("Choose"),
        accept_label: None,
        modal: true,
        current_folder: None,
        current_file: None,
        filters: vec![
            PortalFilter {
                label: String::from("Text"),
                patterns: vec![Pattern::Mime(String::from("text/plain"))],
            },
            PortalFilter {
                label: String::from("Any"),
                patterns: vec![Pattern::Mime(String::from("*/*"))],
            },
        ],
        current_filter: None,
        choices: Vec::new(),
        mode: Mode::Open {
            multiple: false,
            directory: false,
        },
    };
    let options = Options::from_request(request).expect("build portal MIME options");
    assert!(options.matches_type(0, Path::new("report.bin"), Some("text/plain")));
    assert!(options.matches_type(0, Path::new("script.bin"), Some("text/x-python")));
    assert!(!options.matches_type(0, Path::new("archive.bin"), Some("application/zip")));
    assert!(options.matches_type(1, Path::new("unknown.xyz"), None));
}

#[test]
fn save_files_mode_hides_name_input_resolves_folder_and_allocates_unique_targets() {
    use crate::entities::file::directory::Entry;

    let temp = tempfile::tempdir().expect("create temp directory");
    let current_dir = temp.path().to_path_buf();
    let subfolder = current_dir.join("export");
    fs::create_dir(&subfolder).expect("create subfolder");
    fs::write(subfolder.join("one.txt"), b"existing").expect("write colliding file");
    let regular_file = current_dir.join("ignored.txt");
    fs::write(&regular_file, b"file").expect("write regular file");

    let request = Request {
        app_id: String::new(),
        parent_window: String::new(),
        title: String::from("Save Files"),
        accept_label: None,
        modal: true,
        current_folder: Some(current_dir.clone().into_os_string()),
        current_file: None,
        filters: Vec::new(),
        current_filter: None,
        choices: Vec::new(),
        mode: Mode::SaveFiles {
            names: vec![OsString::from("one.txt"), OsString::from("two.txt")],
        },
    };
    let options = Options::from_request(request).expect("build SaveFiles options");
    let mut session = Session::new(options);

    // SaveFiles is a folder chooser: no single-file save name input and no read-only toggle.
    assert!(!session.shows_save_name_input());
    assert!(!session.supports_read_only());
    assert_eq!(session.accept_label_parts(), (None, "picker-save"));
    assert_eq!(
        session.handle_activated_file(&regular_file),
        ActivatedFile::Ignore
    );

    // With empty typed_save and no selection, falls back to current_dir.
    assert_eq!(
        session.resolve_candidates("", Some(&current_dir), &[]),
        Some(vec![current_dir.clone()])
    );

    // With a selected subfolder and empty typed_save, chooses the selected folder.
    let folder_entry = Entry::inspect(&subfolder).expect("inspect subfolder");
    let candidates = session
        .resolve_candidates("", Some(&current_dir), &[Some(&folder_entry)])
        .expect("resolve selected folder for SaveFiles");
    assert_eq!(candidates, vec![subfolder.clone()]);

    // Accepting routes into AcceptPlan::SaveFiles (NOT single-file AcceptPlan::Save).
    let plan = session
        .begin_accept(candidates)
        .expect("begin_accept for SaveFiles");
    match plan {
        AcceptPlan::SaveFiles { mode, folder } => {
            assert_eq!(folder, subfolder);
            let decision =
                prepare_save_targets(&mode, vec![folder]).expect("prepare SaveFiles targets");
            assert_eq!(
                decision,
                SaveDecision::Ready(vec![
                    subfolder.join("one (1).txt"),
                    subfolder.join("two.txt"),
                ])
            );
        }
        other => panic!("expected AcceptPlan::SaveFiles, got {other:?}"),
    }
}

#[test]
fn pending_output_writes_off_session_and_records_outcome_once() {
    let temp = tempfile::tempdir().expect("create temp directory");
    let file = temp.path().join("picked.txt");
    fs::write(&file, b"data").expect("write file");

    let mut options = Options::default();
    let slot = options.bind_outcome();
    let mut session = Session::new(options);

    let pending = session
        .begin_complete(vec![file.clone()])
        .expect("freeze pending output");
    assert!(
        session.is_busy(),
        "session must stay busy once completion begins"
    );
    assert!(
        session.begin_complete(vec![file.clone()]).is_none(),
        "second begin_complete must be rejected"
    );
    assert!(
        !session.cancel(),
        "cancel after begin_complete must not overwrite outcome"
    );

    // PendingOutput is Send and can be written without borrowing Session.
    let mut buf = Vec::new();
    pending.write_to(&mut buf).expect("write frozen output");
    assert_eq!(slot.get(), Outcome::Confirmed);
    let output_str = String::from_utf8(buf).expect("valid utf-8 JSON");
    assert!(output_str.contains("picked.txt"));
}
