use std::{collections::HashSet, io::Cursor, path::PathBuf, sync::Arc};

use gds::service::{
    desktop::file_uri::{encode_local_file_uri, local_hostname},
    image::source::Format,
};
use serde::Deserialize;

use super::{
    CAPTURE_APP_ID, LaunchMode, STANDARD_APP_ID, StartupOutcome, read_bounded_stdin,
    resolve_startup_with_reader,
};
use crate::app::cli::Arguments;

fn base_args() -> Arguments {
    Arguments {
        file: None,
        stdin: false,
        clipboard: false,
        output: None,
        copy_on_save: false,
        early_exit: false,
        enable_logs: false,
    }
}

#[test]
fn empty_stdin_causes_silent_exit_before_gui() {
    let args = Arguments {
        stdin: true,
        copy_on_save: true,
        early_exit: true,
        ..base_args()
    };
    let outcome =
        resolve_startup_with_reader(&args, Cursor::new(Vec::<u8>::new())).expect("empty stdin");
    assert_eq!(outcome, StartupOutcome::SilentExit);

    let dash_args = Arguments {
        file: Some(PathBuf::from("-")),
        ..base_args()
    };
    let dash_outcome = resolve_startup_with_reader(&dash_args, Cursor::new(Vec::<u8>::new()))
        .expect("empty dash stdin");
    assert_eq!(dash_outcome, StartupOutcome::SilentExit);
}

#[test]
fn capture_modes_assign_capture_app_id_while_viewer_uses_standard_id() {
    let stdin_args = Arguments {
        stdin: true,
        early_exit: true,
        ..base_args()
    };
    let StartupOutcome::Launch(stdin_cfg) =
        resolve_startup_with_reader(&stdin_args, Cursor::new(b"\x89PNG\r\n\x1a\n".to_vec()))
            .expect("non-empty stdin")
    else {
        panic!("expected launch for non-empty stdin");
    };
    assert_eq!(stdin_cfg.app_id, CAPTURE_APP_ID);
    assert!(stdin_cfg.is_capture);
    assert!(stdin_cfg.workflow.early_exit);
    assert_eq!(
        stdin_cfg.mode,
        LaunchMode::Stdin(Arc::from(b"\x89PNG\r\n\x1a\n".as_slice()))
    );

    let viewer_args = Arguments {
        file: Some(PathBuf::from("/tmp/photo.png")),
        ..base_args()
    };
    let StartupOutcome::Launch(viewer_cfg) =
        resolve_startup_with_reader(&viewer_args, Cursor::new(Vec::<u8>::new()))
            .expect("file launch")
    else {
        panic!("expected launch for file");
    };
    assert_eq!(viewer_cfg.app_id, STANDARD_APP_ID);
    assert!(!viewer_cfg.is_capture);
    assert_eq!(
        viewer_cfg.mode,
        LaunchMode::OpenFile(PathBuf::from("/tmp/photo.png"))
    );
}

#[test]
fn relative_cli_file_and_output_paths_resolve_against_cwd() {
    let cwd = std::env::current_dir().expect("cwd");
    let args = Arguments {
        file: Some(PathBuf::from("./photo.png")),
        output: Some(PathBuf::from("out.png")),
        ..base_args()
    };
    let StartupOutcome::Launch(cfg) =
        resolve_startup_with_reader(&args, Cursor::new(Vec::<u8>::new())).expect("relative paths")
    else {
        panic!("expected launch");
    };
    assert_eq!(cfg.mode, LaunchMode::OpenFile(cwd.join("photo.png")));
    assert_eq!(cfg.workflow.output, Some(cwd.join("out.png")));
}

#[test]
fn directory_cli_path_resolves_to_open_directory_mode() {
    let dir = tempfile::tempdir().expect("tempdir");
    let args = Arguments {
        file: Some(dir.path().to_path_buf()),
        ..base_args()
    };
    let StartupOutcome::Launch(cfg) =
        resolve_startup_with_reader(&args, Cursor::new(Vec::<u8>::new()))
            .expect("directory launch")
    else {
        panic!("expected launch for directory");
    };
    assert_eq!(cfg.app_id, STANDARD_APP_ID);
    assert!(!cfg.is_capture);
    assert_eq!(
        cfg.mode,
        LaunchMode::OpenDirectory(dir.path().to_path_buf())
    );
}

#[test]
fn bounded_stdin_rejects_oversized_payload() {
    let err =
        read_bounded_stdin(Cursor::new(vec![1u8; 32]), 16).expect_err("oversized stdin must fail");
    assert!(err.to_string().contains("exceeds 16 byte limit"));
}

#[test]
fn local_file_uri_cli_argument_decodes_to_local_path_or_directory() {
    let encoded_args = Arguments {
        file: Some(PathBuf::from("file:///tmp/my%20photo.png")),
        ..base_args()
    };
    let StartupOutcome::Launch(encoded_cfg) =
        resolve_startup_with_reader(&encoded_args, Cursor::new(Vec::<u8>::new()))
            .expect("encoded file URI")
    else {
        panic!("expected launch for encoded file URI");
    };
    assert_eq!(
        encoded_cfg.mode,
        LaunchMode::OpenFile(PathBuf::from("/tmp/my photo.png"))
    );

    let localhost_args = Arguments {
        file: Some(PathBuf::from("FILE://localhost/tmp/./photo.webp")),
        ..base_args()
    };
    let StartupOutcome::Launch(localhost_cfg) =
        resolve_startup_with_reader(&localhost_args, Cursor::new(Vec::<u8>::new()))
            .expect("localhost file URI")
    else {
        panic!("expected launch for localhost file URI");
    };
    assert_eq!(
        localhost_cfg.mode,
        LaunchMode::OpenFile(PathBuf::from("/tmp/photo.webp"))
    );

    let single_slash_args = Arguments {
        file: Some(PathBuf::from("file:/tmp/photo.png")),
        ..base_args()
    };
    let StartupOutcome::Launch(single_slash_cfg) =
        resolve_startup_with_reader(&single_slash_args, Cursor::new(Vec::<u8>::new()))
            .expect("RFC 8089 single-slash file URI")
    else {
        panic!("expected launch for single-slash file URI");
    };
    assert_eq!(
        single_slash_cfg.mode,
        LaunchMode::OpenFile(PathBuf::from("/tmp/photo.png"))
    );

    if let Some(host) = local_hostname() {
        let host_args = Arguments {
            file: Some(PathBuf::from(format!("file://{host}/tmp/local%20shot.png"))),
            ..base_args()
        };
        let StartupOutcome::Launch(host_cfg) =
            resolve_startup_with_reader(&host_args, Cursor::new(Vec::<u8>::new()))
                .expect("local hostname file URI")
        else {
            panic!("expected launch for local hostname file URI");
        };
        assert_eq!(
            host_cfg.mode,
            LaunchMode::OpenFile(PathBuf::from("/tmp/local shot.png"))
        );
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let dir_uri = encode_local_file_uri(dir.path());
    let dir_args = Arguments {
        file: Some(PathBuf::from(dir_uri)),
        ..base_args()
    };
    let StartupOutcome::Launch(dir_cfg) =
        resolve_startup_with_reader(&dir_args, Cursor::new(Vec::<u8>::new()))
            .expect("directory file URI")
    else {
        panic!("expected launch for directory file URI");
    };
    assert_eq!(
        dir_cfg.mode,
        LaunchMode::OpenDirectory(dir.path().to_path_buf())
    );
}

#[test]
fn invalid_or_remote_file_uri_cli_argument_fails() {
    let remote = Arguments {
        file: Some(PathBuf::from("file://remote-host/tmp/photo.png")),
        ..base_args()
    };
    assert!(resolve_startup_with_reader(&remote, Cursor::new(Vec::<u8>::new())).is_err());

    let query = Arguments {
        file: Some(PathBuf::from("file:///tmp/photo.png?raw=1")),
        ..base_args()
    };
    assert!(resolve_startup_with_reader(&query, Cursor::new(Vec::<u8>::new())).is_err());
}

#[test]
fn desktop_mime_types_manifest_matches_supported_formats() {
    #[derive(Deserialize)]
    struct MimeManifest {
        mime_types: Vec<String>,
    }

    let manifest: MimeManifest =
        toml::from_str(include_str!("../../../../../assets/images/mime-types.toml"))
            .expect("valid assets/images/mime-types.toml");
    assert!(!manifest.mime_types.is_empty());

    let unique: HashSet<&str> = manifest.mime_types.iter().map(String::as_str).collect();
    assert_eq!(unique.len(), manifest.mime_types.len());

    let unsupported: Vec<&str> = manifest
        .mime_types
        .iter()
        .map(String::as_str)
        .filter(|mime| Format::from_mime(mime).is_none())
        .collect();
    assert!(
        unsupported.is_empty(),
        "desktop MIME types missing from Format::from_mime: {unsupported:?}"
    );
}
