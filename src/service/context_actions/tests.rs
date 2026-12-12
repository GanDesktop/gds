use std::{
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::service::desktop::mime::MimeDatabase;

use super::{
    loader::{ScriptDirs, ScriptNode, load_scripts_from_dirs},
    matcher::{SelectionContext, TargetItem, matches_predicate},
    model::{
        Capabilities, CountRule, EntryKindFilter, PatternList, Predicate, TargetSurface,
        compile_glob_filter, parse_capabilities, parse_pattern_list,
    },
    runner::{BackgroundCommand, BackgroundError, build_script_command, run_background_command},
};

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

#[cfg(unix)]
fn write_executable_script(path: &Path, content: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    write_file(path, content);
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn empty_mime_db() -> MimeDatabase {
    MimeDatabase::from_base_directories(&[])
}

#[test]
fn predicate_matches_mime_extensions_globs_capabilities_and_background() {
    let pred = Predicate {
        surface: TargetSurface::Selection,
        selection: CountRule::Range {
            min: 1,
            max: Some(8),
        },
        schemes: PatternList {
            include: vec!["file".to_owned()],
            exclude: Vec::new(),
        },
        kinds: vec![EntryKindFilter::File],
        mime_types: parse_pattern_list(vec!["image/*".into(), "!image/svg+xml".into()], false),
        extensions: parse_pattern_list(vec!["jpg".into(), ".png".into()], true),
        basenames: compile_glob_filter(&["photo*".into()], false, false).unwrap(),
        folders: compile_glob_filter(&["/tmp*".into()], true, true).unwrap(),
        capabilities: parse_capabilities(&["writable".into(), "local".into()]).unwrap(),
    };

    let file_path = PathBuf::from("/tmp/photo.JPG");
    let item = TargetItem {
        path: Some(&file_path),
        uri: "file:///tmp/photo.JPG",
        scheme: "file",
        file_name: OsStr::new("photo.JPG"),
        parent_dir: Some(Path::new("/tmp")),
        kind: EntryKindFilter::File,
        mime: "image/jpeg",
        capabilities: Capabilities {
            readable: true,
            writable: true,
            executable: false,
            owner: true,
            local: true,
        },
    };
    let locales = vec!["zh_CN".to_owned()];
    let ctx = SelectionContext {
        surface: TargetSurface::Selection,
        current_dir: Some(Path::new("/tmp")),
        current_dir_uri: Some("file:///tmp"),
        current_dir_scheme: "file",
        current_dir_capabilities: item.capabilities,
        items: std::slice::from_ref(&item),
        locales: &locales,
    };

    assert!(matches_predicate(&pred, &ctx, &empty_mime_db()));

    // Negated MIME exclusion rejects SVG.
    let mut svg_item = item.clone();
    svg_item.file_name = OsStr::new("photo.png");
    svg_item.mime = "image/svg+xml";
    let svg_ctx = SelectionContext {
        items: std::slice::from_ref(&svg_item),
        ..ctx.clone()
    };
    assert!(!matches_predicate(&pred, &svg_ctx, &empty_mime_db()));

    // Surface mismatch rejects directory background.
    let bg_ctx = SelectionContext {
        surface: TargetSurface::Background,
        items: &[],
        ..ctx
    };
    assert!(!matches_predicate(&pred, &bg_ctx, &empty_mime_db()));
}

#[cfg(unix)]
#[test]
fn scripts_directory_builds_nested_submenus_shadows_system_and_rejects_world_writable() {
    use std::os::unix::fs::PermissionsExt as _;

    let temp = tempfile::tempdir().unwrap();
    let user_scripts = temp.path().join("user/scripts");
    let sys_scripts = temp.path().join("sys/scripts");

    let user_root = user_scripts.join("copy-hash.sh");
    let sys_shadowed = sys_scripts.join("copy-hash.sh");
    let nested_script = user_scripts.join("images/convert-webp.sh");
    let sys_nested_extra = sys_scripts.join("images/resize.sh");
    let non_exec = user_scripts.join("README.txt");
    let world_writable = user_scripts.join("unsafe.sh");

    write_executable_script(&user_root, "#!/bin/sh\necho user\n");
    write_executable_script(&sys_shadowed, "#!/bin/sh\necho sys\n");
    write_executable_script(&nested_script, "#!/bin/sh\necho nested\n");
    write_executable_script(&sys_nested_extra, "#!/bin/sh\necho resize\n");
    write_file(&non_exec, "not executable");
    write_executable_script(&world_writable, "#!/bin/sh\necho bad\n");
    fs::set_permissions(&world_writable, fs::Permissions::from_mode(0o777)).unwrap();

    let dirs = ScriptDirs {
        script_dirs: vec![(user_scripts, true), (sys_scripts, false)],
    };
    let catalog = load_scripts_from_dirs(&dirs);
    assert_eq!(catalog.nodes.len(), 2);
    assert!(
        catalog
            .diagnostics
            .iter()
            .any(|d| d.message.contains("world-writable"))
    );

    assert!(catalog.nodes.iter().any(|node| matches!(
        node,
        ScriptNode::Script { label, path } if label == "copy-hash.sh" && path == &user_root
    )));
    assert!(catalog.nodes.iter().any(|node| matches!(
        node,
        ScriptNode::Folder { label, children } if label == "images" && children.len() == 2
    )));

    let bg_ctx = SelectionContext {
        surface: TargetSurface::Background,
        current_dir: Some(Path::new("/tmp")),
        current_dir_uri: Some("file:///tmp"),
        current_dir_scheme: "file",
        current_dir_capabilities: Capabilities {
            readable: true,
            writable: true,
            executable: true,
            owner: true,
            local: true,
        },
        items: &[],
        locales: &[],
    };
    let bg_cmd = build_script_command(&user_root, &bg_ctx, Some(Path::new("/home/test"))).unwrap();
    assert_eq!(bg_cmd.program, user_root.as_os_str());
    assert_eq!(bg_cmd.args, vec![OsString::from("/tmp")]);
    assert_eq!(bg_cmd.cwd, PathBuf::from("/tmp"));
    assert!(bg_cmd.env.contains(&(
        OsString::from("GDS_FILES_SURFACE"),
        OsString::from("background")
    )));

    let file_path = PathBuf::from("/tmp/notes.txt");
    let item = TargetItem {
        path: Some(&file_path),
        uri: "file:///tmp/notes.txt",
        scheme: "file",
        file_name: OsStr::new("notes.txt"),
        parent_dir: Some(Path::new("/tmp")),
        kind: EntryKindFilter::File,
        mime: "text/plain",
        capabilities: Capabilities::default(),
    };
    let sel_ctx = SelectionContext {
        surface: TargetSurface::Selection,
        items: std::slice::from_ref(&item),
        ..bg_ctx
    };
    let sel_cmd = build_script_command(&user_root, &sel_ctx, None).unwrap();
    assert_eq!(sel_cmd.args, vec![OsString::from("/tmp/notes.txt")]);
    assert!(sel_cmd.env.contains(&(
        OsString::from("GDS_FILES_SELECTED_COUNT"),
        OsString::from("1")
    )));
    assert!(sel_cmd.env.contains(&(
        OsString::from("GDS_FILES_SELECTED_PATHS"),
        OsString::from("/tmp/notes.txt")
    )));
}

#[cfg(unix)]
#[tokio::test]
async fn background_runner_streams_output_and_cancels_process_group() {
    let temp = tempfile::tempdir().unwrap();
    let (tx, rx) = watch::channel(None);
    let cancel = CancellationToken::new();

    let ok_cmd = BackgroundCommand {
        program: OsString::from("sh"),
        args: vec![
            OsString::from("-c"),
            OsString::from("echo step-1; echo step-2"),
        ],
        cwd: temp.path().to_path_buf(),
        env: Vec::new(),
    };
    let outcome = run_background_command(&ok_cmd, &cancel, Some(Duration::from_secs(5)), &tx)
        .await
        .unwrap();
    assert!(outcome.success());
    assert_eq!(outcome.summary_line().as_deref(), Some("step-2"));
    assert_eq!(rx.borrow().as_deref(), Some("step-2"));

    // Verify timeout terminates cleanly.
    let slow_cmd = BackgroundCommand {
        program: OsString::from("sh"),
        args: vec![OsString::from("-c"), OsString::from("sleep 30")],
        cwd: temp.path().to_path_buf(),
        env: Vec::new(),
    };
    let timed =
        run_background_command(&slow_cmd, &cancel, Some(Duration::from_millis(80)), &tx).await;
    assert!(matches!(timed, Err(BackgroundError::TimedOut(_))));
}
