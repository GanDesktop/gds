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
    ExpandError,
    expand::expand_action,
    loader::{SearchDirs, load_from_dirs},
    matcher::{MatchedNode, SelectionContext, TargetItem, action_matches, match_catalog},
    model::{
        BackgroundNotify, Capabilities, CloseOnExit, EntryKindFilter, ExecutionMode, IconSpec,
        TargetSurface,
    },
    runner::{BackgroundError, run_background_command},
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
fn loads_toml_menus_actions_shadowing_and_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let user_actions = temp.path().join("user/actions");
    let sys_actions = temp.path().join("sys/actions");

    write_file(
        &sys_actions.join("10-shared.toml"),
        r#"
version = 1

[[actions]]
id = "from-system"
label = "System Action"

[actions.run]
argv = ["echo", "%F"]
"#,
    );

    // Same filename in user dir shadows the system file completely.
    write_file(
        &user_actions.join("10-shared.toml"),
        r#"
version = 1

[[menus]]
id = "media"
label = { default = "Media", "zh-CN" = "媒体工具" }
icon = "image"
placement = "top_level"
order = 5

[[actions]]
id = "strip-exif"
label = { default = "Strip EXIF", "zh-CN" = "清除 EXIF" }
tooltip = "Remove image metadata"
icon = { theme = "image-x-generic", fallback = "image" }
submenu = "media"
order = 1

[actions.when]
surface = "selection"
selection = { min = 1, max = 8 }
kinds = ["file"]
mime_types = ["image/*", "!image/svg+xml"]
extensions = ["jpg", "png"]
capabilities = ["writable", "local"]

[actions.run]
argv = ["sh", "-c", "printf '%%s' \"$@\"", "_", "%F"]
mode = "background"
notify = "on_error"
timeout_secs = 30
"#,
    );

    // Invalid plural embedded inside a token produces a clear diagnostic without blocking valid files.
    write_file(
        &user_actions.join("20-bad.toml"),
        r#"
version = 1

[[actions]]
id = "bad-plural"
label = "Bad"

[actions.run]
argv = ["echo", "--files=%F"]
"#,
    );

    // Cyclic submenu references are detached safely with a diagnostic.
    write_file(
        &user_actions.join("30-cycle.toml"),
        r#"
version = 1

[[menus]]
id = "a"
label = "A"
parent = "b"

[[menus]]
id = "b"
label = "B"
parent = "a"
"#,
    );

    let dirs = SearchDirs {
        action_dirs: vec![(user_actions, true), (sys_actions, false)],
        script_dirs: Vec::new(),
    };
    let catalog = load_from_dirs(&dirs);

    assert!(catalog.action("from-system").is_none());
    let strip = catalog.action("strip-exif").expect("valid action loaded");
    assert_eq!(strip.run.mode, ExecutionMode::Background);
    assert_eq!(strip.run.notify, BackgroundNotify::OnError);
    assert_eq!(strip.run.timeout, Some(Duration::from_secs(30)));
    assert_eq!(
        strip.icon,
        Some(IconSpec::Theme {
            name: "image-x-generic".to_owned(),
            fallback: Some("image".to_owned()),
        })
    );
    assert!(
        catalog
            .diagnostics
            .iter()
            .any(|d| d.message.contains("standalone argv element"))
    );
    assert!(
        catalog
            .diagnostics
            .iter()
            .any(|d| d.message.contains("circular parent reference"))
    );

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

    let matched = match_catalog(&catalog, &ctx, &empty_mime_db());
    assert!(matched.actions_submenu.is_empty());
    assert_eq!(matched.top_level.len(), 1);
    match &matched.top_level[0] {
        MatchedNode::Submenu {
            label, children, ..
        } => {
            assert_eq!(label, "媒体工具");
            assert_eq!(children.len(), 1);
            match &children[0] {
                MatchedNode::Action { label, tooltip, .. } => {
                    assert_eq!(label, "清除 EXIF");
                    assert_eq!(tooltip.as_deref(), Some("Remove image metadata"));
                }
                other => panic!("expected action child, got {other:?}"),
            }
        }
        other => panic!("expected top-level submenu, got {other:?}"),
    }

    // Negated MIME exclusion hides the action for SVG.
    let mut svg_item = item.clone();
    svg_item.file_name = OsStr::new("logo.png");
    svg_item.mime = "image/svg+xml";
    let svg_ctx = SelectionContext {
        items: std::slice::from_ref(&svg_item),
        ..ctx
    };
    assert!(!action_matches(strip, &svg_ctx, &empty_mime_db()));
}

#[cfg(unix)]
#[test]
fn scripts_directory_builds_nested_submenus_and_ignores_non_executable_or_world_writable() {
    use std::os::unix::fs::PermissionsExt as _;

    let temp = tempfile::tempdir().unwrap();
    let scripts_dir = temp.path().join("scripts");
    let root_script = scripts_dir.join("copy-hash.sh");
    let nested_script = scripts_dir.join("images/convert-webp.sh");
    let non_exec = scripts_dir.join("README.txt");
    let world_writable = scripts_dir.join("unsafe.sh");

    write_executable_script(&root_script, "#!/bin/sh\necho ok\n");
    write_executable_script(&nested_script, "#!/bin/sh\necho nested\n");
    write_file(&non_exec, "not executable");
    write_executable_script(&world_writable, "#!/bin/sh\necho bad\n");
    fs::set_permissions(&world_writable, fs::Permissions::from_mode(0o777)).unwrap();

    let dirs = SearchDirs {
        action_dirs: Vec::new(),
        script_dirs: vec![(scripts_dir, true)],
    };
    let catalog = load_from_dirs(&dirs);
    assert_eq!(catalog.actions.len(), 2);
    assert!(
        catalog
            .diagnostics
            .iter()
            .any(|d| d.message.contains("world-writable"))
    );

    let ctx = SelectionContext {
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
    let matched = match_catalog(&catalog, &ctx, &empty_mime_db());
    assert_eq!(matched.scripts_submenu.len(), 2);
    assert!(matched.scripts_submenu.iter().any(|n| matches!(
        n,
        MatchedNode::Submenu { label, children, .. } if label == "images" && children.len() == 1
    )));

    let script_action = catalog
        .actions
        .iter()
        .find(|a| a.id.ends_with("copy-hash.sh"))
        .unwrap();
    let expanded = expand_action(script_action, &ctx, Some(Path::new("/home/test"))).unwrap();
    assert_eq!(expanded.commands.len(), 1);
    assert_eq!(expanded.commands[0].program, root_script.as_os_str());
    assert_eq!(expanded.commands[0].args, vec![OsString::from("/tmp")]);
}

#[cfg(unix)]
#[test]
fn expand_preserves_non_utf8_bytes_and_enforces_max_spawns() {
    use std::os::unix::ffi::OsStrExt as _;

    let temp = tempfile::tempdir().unwrap();
    let actions_dir = temp.path().join("actions");
    write_file(
        &actions_dir.join("10-per-item.toml"),
        r#"
version = 1

[[actions]]
id = "inspect"
label = "Inspect"

[actions.run]
argv = ["stat", "--", "%f", "%w.bak"]
mode = "embedded_terminal"
close_on_exit = "always"
max_spawns = 2
"#,
    );

    let catalog = load_from_dirs(&SearchDirs {
        action_dirs: vec![(actions_dir, true)],
        script_dirs: Vec::new(),
    });
    let action = catalog.action("inspect").unwrap();
    assert_eq!(action.run.mode, ExecutionMode::EmbeddedTerminal);
    assert_eq!(action.run.close_on_exit, CloseOnExit::Always);

    let raw_name = OsStr::from_bytes(b"bad-\xff-name.txt");
    let raw_path = Path::new("/tmp").join(raw_name);
    let item1 = TargetItem {
        path: Some(&raw_path),
        uri: "file:///tmp/bad-%FF-name.txt",
        scheme: "file",
        file_name: raw_name,
        parent_dir: Some(Path::new("/tmp")),
        kind: EntryKindFilter::File,
        mime: "text/plain",
        capabilities: Capabilities::default(),
    };
    let item2 = item1.clone();
    let item3 = item1.clone();

    let two_items = [item1.clone(), item2];
    let ctx_two = SelectionContext {
        surface: TargetSurface::Selection,
        current_dir: Some(Path::new("/tmp")),
        current_dir_uri: Some("file:///tmp"),
        current_dir_scheme: "file",
        current_dir_capabilities: Capabilities::default(),
        items: &two_items,
        locales: &[],
    };
    let batch = expand_action(action, &ctx_two, None).unwrap();
    assert_eq!(batch.commands.len(), 2);
    assert_eq!(batch.commands[0].args[1], raw_path.as_os_str());
    assert_eq!(batch.commands[0].args[2].as_bytes(), b"bad-\xff-name.bak");

    let three_items = [item1, two_items[1].clone(), item3];
    let ctx_three = SelectionContext {
        items: &three_items,
        ..ctx_two
    };
    assert!(matches!(
        expand_action(action, &ctx_three, None),
        Err(ExpandError::TooManySpawns {
            count: 3,
            limit: 2,
            ..
        })
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn background_runner_streams_output_and_cancels_process_group() {
    let temp = tempfile::tempdir().unwrap();
    let (tx, rx) = watch::channel(None);
    let cancel = CancellationToken::new();

    let ok_cmd = super::ExpandedCommand {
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
    let slow_cmd = super::ExpandedCommand {
        program: OsString::from("sh"),
        args: vec![OsString::from("-c"), OsString::from("sleep 30")],
        cwd: temp.path().to_path_buf(),
        env: Vec::new(),
    };
    let timed =
        run_background_command(&slow_cmd, &cancel, Some(Duration::from_millis(80)), &tx).await;
    assert!(matches!(timed, Err(BackgroundError::TimedOut(_))));
}
