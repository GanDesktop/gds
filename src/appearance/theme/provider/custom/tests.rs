use super::*;

#[test]
fn user_theme_catalog_and_palette_validation() {
    let root = tempfile::tempdir().expect("theme directory");
    std::fs::create_dir(root.path().join("personal")).expect("subdirectory");
    let text = include_str!("../builtin/assets/bamboo.toml");
    let path = root.path().join("personal/bamboo.toml");
    std::fs::write(&path, text).expect("theme");
    assert_eq!(
        catalog_at(root.path()).expect("catalog"),
        vec![Entry {
            path: PathBuf::from("personal/bamboo.toml"),
            metadata: Definition::parse_custom(text, &path).expect("definition").0,
        }]
    );
    let catalog = catalog_at(root.path()).expect("catalog");
    let metadata = &catalog[0].metadata;
    assert_eq!(metadata.display_name("zh-CN"), "竹林");
    assert_eq!(metadata.display_name("fr-FR"), "Bamboo");
    assert!(
        parse(
            &text.replace("name = \"Bamboo\"", "name = \"\""),
            path.clone(),
            Mode::Dark
        )
        .is_err()
    );
    assert!(
        parse(
            &text.replace("schema_version = 1", "schema_version = 999"),
            path.clone(),
            Mode::Dark
        )
        .is_err()
    );
    assert!(
        parse(
            &text.replace("name = \"Bamboo\"", ""),
            path.clone(),
            Mode::Dark
        )
        .is_err()
    );
    assert!(
        parse(
            &text.replace("schema_version = 1", ""),
            path.clone(),
            Mode::Dark
        )
        .is_ok()
    );
    let light = parse(text, path.clone(), Mode::Light).expect("light variant");
    let dark = parse(text, path.clone(), Mode::Dark).expect("dark variant");
    assert_ne!(light.palette, dark.palette);
    assert_eq!(dark.source_path.as_ref(), Some(&path));
    assert!(
        parse(
            &text.replace("#f9fbf7", "invalid"),
            path.clone(),
            Mode::Light
        )
        .is_err()
    );
    assert!(parse("[dark]", path, Mode::Dark).is_err());
    assert!(resolve(Path::new("../app/files/settings.toml")).is_err());
}

#[cfg(unix)]
#[test]
fn custom_theme_rejects_fifo_and_non_utf8_paths_without_blocking() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    let root = tempfile::tempdir().expect("theme directory");
    let text = include_str!("../builtin/assets/bamboo.toml");
    let real_path = root.path().join("bamboo.toml");
    std::fs::write(&real_path, text).expect("theme file");

    let fifo_path = root.path().join("named_pipe.toml");
    nix::unistd::mkfifo(&fifo_path, nix::sys::stat::Mode::S_IRWXU).expect("create fifo");
    let symlink_to_fifo = root.path().join("link_pipe.toml");
    std::os::unix::fs::symlink(&fifo_path, &symlink_to_fifo).expect("symlink to fifo");

    let non_utf8_name = OsString::from_vec(b"bad_\xff_theme.toml".to_vec());
    let non_utf8_rel = PathBuf::from(&non_utf8_name);
    assert!(validate_relative_path(&non_utf8_rel).is_err());
    assert!(resolve(&non_utf8_rel).is_err());
    std::fs::write(root.path().join(&non_utf8_name), text).expect("non-utf8 theme file");

    assert!(read(&fifo_path).is_err());
    assert!(read(&symlink_to_fifo).is_err());

    let entries = catalog_at(root.path()).expect("catalog ignores fifo and non-utf8 files");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, PathBuf::from("bamboo.toml"));
}
