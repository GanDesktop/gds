use std::path::PathBuf;

use gds::service::archive::{CompressionLevel, WriteFormat};
use zgui::prelude::{AnyView, GetUntracked as _};

use super::{
    CompressSnapshot, CompressValidationError, format_from_id, format_id, level_from_id, level_id,
    replace_format_extension, stem_selection_end, validate_compress_form,
};
use crate::{
    entities::location::volumes::Snapshot,
    pages::workspace::{
        panes::render_compress_dialog,
        shell::chrome::tests::run_browser_harness,
        state::model::{CompressRequest, Prompt},
    },
};

#[test]
fn format_and_level_ids_round_trip_cleanly() {
    for fmt in super::SUPPORTED_FORMATS {
        assert_eq!(format_from_id(format_id(fmt)), Some(fmt));
    }
    assert_eq!(format_from_id("unknown"), None);

    for level in [
        CompressionLevel::Fast,
        CompressionLevel::Normal,
        CompressionLevel::Maximum,
    ] {
        assert_eq!(level_from_id(level_id(level)), Some(level));
    }
    assert_eq!(level_from_id("ultra"), None);
}

#[test]
fn replace_format_extension_handles_compound_and_case_insensitive_suffixes() {
    assert_eq!(
        replace_format_extension("notes.zip", WriteFormat::Zip, WriteFormat::TarZst),
        "notes.tar.zst"
    );
    assert_eq!(
        replace_format_extension("backup.TAR.ZST", WriteFormat::TarZst, WriteFormat::SevenZ),
        "backup.7z"
    );
    assert_eq!(
        replace_format_extension("project.v1.2.tar.gz", WriteFormat::TarGz, WriteFormat::Zip),
        "project.v1.2.zip"
    );
    assert_eq!(
        replace_format_extension(".zip", WriteFormat::Zip, WriteFormat::TarGz),
        "archive.tar.gz"
    );
    assert_eq!(stem_selection_end("backup.tar.zst", WriteFormat::TarZst), 6);
    assert_eq!(stem_selection_end("notes.zip", WriteFormat::Zip), 5);
}

#[test]
fn validate_compress_form_checks_name_and_password_confirmation() {
    assert_eq!(
        validate_compress_form("", WriteFormat::Zip, "", ""),
        Err(CompressValidationError::EmptyName)
    );
    assert_eq!(
        validate_compress_form("   ", WriteFormat::Zip, "", ""),
        Err(CompressValidationError::EmptyName)
    );
    assert_eq!(
        validate_compress_form("dir/bad.zip", WriteFormat::Zip, "", ""),
        Err(CompressValidationError::InvalidName)
    );
    assert_eq!(
        validate_compress_form("bad\0name.zip", WriteFormat::Zip, "", ""),
        Err(CompressValidationError::InvalidName)
    );
    assert_eq!(
        validate_compress_form("..", WriteFormat::Zip, "", ""),
        Err(CompressValidationError::InvalidName)
    );
    assert_eq!(
        validate_compress_form("secret.zip", WriteFormat::Zip, "abc", "xyz"),
        Err(CompressValidationError::PasswordMismatch)
    );
    assert_eq!(
        validate_compress_form("secret.7z", WriteFormat::SevenZ, "abc", "xyz"),
        Err(CompressValidationError::PasswordMismatch)
    );
    // Formats without encryption ignore leftover password fields cleanly.
    assert_eq!(
        validate_compress_form("archive.tar.zst", WriteFormat::TarZst, "abc", "xyz"),
        Ok("archive.tar.zst".to_owned())
    );
    // Missing extension is appended to match the selected WriteFormat.
    assert_eq!(
        validate_compress_form("release", WriteFormat::TarGz, "", ""),
        Ok("release.tar.gz".to_owned())
    );
    assert_eq!(
        validate_compress_form("release.7z", WriteFormat::SevenZ, "pw", "pw"),
        Ok("release.7z".to_owned())
    );
}

#[test]
fn encryption_and_filename_encryption_capabilities_match_format_matrix() {
    assert!(WriteFormat::Zip.supports_encryption());
    assert!(!WriteFormat::Zip.supports_filename_encryption());
    assert!(WriteFormat::SevenZ.supports_encryption());
    assert!(WriteFormat::SevenZ.supports_filename_encryption());
    for fmt in [
        WriteFormat::Tar,
        WriteFormat::TarGz,
        WriteFormat::TarBz2,
        WriteFormat::TarXz,
        WriteFormat::TarZst,
    ] {
        assert!(!fmt.supports_encryption());
        assert!(!fmt.supports_filename_encryption());
    }
}

#[test]
fn compress_dialog_mounts_inside_workspace_prompt_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let sample = temp.path().join("notes.txt");
    std::fs::write(&sample, b"hello compress").expect("write sample");

    run_browser_harness(
        temp.path(),
        (1100.0, 700.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        |harness, browser| {
            let ctx = browser.context();
            ctx.compress_prompt(CompressRequest {
                sources: vec![sample.clone()],
                initial_name: "notes.zip".to_owned(),
                initial_format: WriteFormat::Zip,
                submit: std::rc::Rc::new(|_| {}),
            });
            harness.settle(4);
            assert!(matches!(
                ctx.prompts().active().get_untracked(),
                Prompt::Compress(_)
            ));
            let snapshot = CompressSnapshot {
                sources: vec![PathBuf::from("a.txt"), PathBuf::from("b.txt")],
                initial_name: "work.7z".to_owned(),
                initial_format: WriteFormat::SevenZ,
            };
            ctx.services().owner.with(|| {
                let _view = render_compress_dialog(
                    snapshot,
                    ctx,
                    ctx.prompts().generation().get_untracked(),
                    std::rc::Rc::new(|_| {}),
                    None,
                );
            });
            ctx.cancel_prompt();
            assert!(matches!(
                ctx.prompts().active().get_untracked(),
                Prompt::Closed
            ));
            harness.settle(32);
        },
    );
}
