use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{DefaultApp, SearchPaths, default_app_for_mime_in};
use crate::service::desktop::mime::MimeDatabase;

struct TestEnv {
    _root: tempfile::TempDir,
    user_config: PathBuf,
    sys_config: PathBuf,
    user_data: PathBuf,
    sys_data: PathBuf,
}

impl TestEnv {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let user_config = root.path().join("config-home");
        let sys_config = root.path().join("config-sys");
        let user_data = root.path().join("data-home");
        let sys_data = root.path().join("data-sys");
        for dir in [&user_config, &sys_config, &user_data, &sys_data] {
            fs::create_dir_all(dir).expect("create test dir");
        }
        Self {
            _root: root,
            user_config,
            sys_config,
            user_data,
            sys_data,
        }
    }

    fn search_paths(&self, desktops: &[&str]) -> SearchPaths {
        SearchPaths {
            config_dirs: vec![self.user_config.clone(), self.sys_config.clone()],
            data_dirs: vec![self.user_data.clone(), self.sys_data.clone()],
            desktops: desktops.iter().map(|d| (*d).to_owned()).collect(),
        }
    }

    fn write_desktop(&self, base: &Path, rel_path: &str, body: &str) {
        let full = base.join("applications").join(rel_path);
        fs::create_dir_all(full.parent().expect("desktop parent")).expect("create app dir");
        fs::write(full, body).expect("write desktop entry");
    }

    fn write_valid_app(&self, base: &Path, rel_path: &str) {
        self.write_desktop(
            base,
            rel_path,
            "[Desktop Entry]\nType=Application\nName=Test App\nExec=true %U\n",
        );
    }

    fn write_mimeapps(&self, path: &Path, body: &str) {
        fs::create_dir_all(path.parent().expect("mimeapps parent")).expect("create mimeapps dir");
        fs::write(path, body).expect("write mimeapps.list");
    }
}

#[test]
fn user_config_mimeapps_beats_system_config() {
    let env = TestEnv::new();
    env.write_valid_app(&env.sys_data, "org.kde.ark.desktop");
    env.write_valid_app(&env.sys_data, "org.gnome.FileRoller.desktop");
    env.write_mimeapps(
        &env.sys_config.join("mimeapps.list"),
        "[Default Applications]\napplication/zip=org.gnome.FileRoller.desktop;\n",
    );
    env.write_mimeapps(
        &env.user_config.join("mimeapps.list"),
        "[Default Applications]\napplication/zip=org.kde.ark.desktop;\n",
    );

    let resolved = default_app_for_mime_in("application/zip", None, &env.search_paths(&[]));
    assert_eq!(resolved, DefaultApp::Explicit("org.kde.ark.desktop".into()));
}

#[test]
fn desktop_specific_mimeapps_beats_generic_and_respects_multi_desktop_order() {
    let env = TestEnv::new();
    env.write_valid_app(&env.sys_data, "generic.desktop");
    env.write_valid_app(&env.sys_data, "gnome.desktop");
    env.write_valid_app(&env.sys_data, "kde.desktop");

    env.write_mimeapps(
        &env.user_config.join("mimeapps.list"),
        "[Default Applications]\napplication/zip=generic.desktop;\n",
    );
    env.write_mimeapps(
        &env.user_config.join("gnome-mimeapps.list"),
        "[Default Applications]\napplication/zip=gnome.desktop;\n",
    );
    env.write_mimeapps(
        &env.user_config.join("kde-mimeapps.list"),
        "[Default Applications]\napplication/zip=kde.desktop;\n",
    );

    assert_eq!(
        default_app_for_mime_in(
            "application/zip",
            None,
            &env.search_paths(&["KDE", "GNOME"])
        ),
        DefaultApp::Explicit("kde.desktop".into())
    );
    assert_eq!(
        default_app_for_mime_in(
            "application/zip",
            None,
            &env.search_paths(&["gnome", "kde"])
        ),
        DefaultApp::Explicit("gnome.desktop".into())
    );
    assert_eq!(
        default_app_for_mime_in("application/zip", None, &env.search_paths(&["niri"])),
        DefaultApp::Explicit("generic.desktop".into())
    );
}

#[test]
fn semicolon_fallback_list_skips_missing_and_picks_first_existing() {
    let env = TestEnv::new();
    env.write_valid_app(&env.sys_data, "existing.desktop");
    env.write_valid_app(&env.sys_data, "later.desktop");
    env.write_mimeapps(
        &env.user_config.join("mimeapps.list"),
        "[Default Applications]\napplication/zip=missing.desktop;existing.desktop;later.desktop;\n",
    );

    let resolved = default_app_for_mime_in("application/zip", None, &env.search_paths(&[]));
    assert_eq!(resolved, DefaultApp::Explicit("existing.desktop".into()));
}

#[test]
fn nonexistent_desktop_file_returns_none_and_ignores_mimeinfo_cache() {
    let env = TestEnv::new();
    env.write_valid_app(&env.sys_data, "cached-only.desktop");
    env.write_mimeapps(
        &env.user_config.join("mimeapps.list"),
        "[Default Applications]\napplication/zip=ghost.desktop;\n",
    );
    env.write_mimeapps(
        &env.sys_data.join("applications/mimeinfo.cache"),
        "[MIME Cache]\napplication/zip=cached-only.desktop;\n",
    );

    assert_eq!(
        default_app_for_mime_in("application/zip", None, &env.search_paths(&[])),
        DefaultApp::None
    );
}

#[test]
fn vendor_subdirectory_desktop_id_resolves_hyphen_to_slash_and_keeps_literal_hyphens() {
    let env = TestEnv::new();
    env.write_valid_app(&env.sys_data, "org/kde/ark.desktop");
    env.write_valid_app(&env.sys_data, "kde4/my-app.desktop");
    env.write_mimeapps(
        &env.user_config.join("mimeapps.list"),
        "[Default Applications]\n\
         application/zip=org-kde-ark.desktop;\n\
         application/x-tar=kde4-my-app.desktop;\n",
    );

    let paths = env.search_paths(&[]);
    assert_eq!(
        default_app_for_mime_in("application/zip", None, &paths),
        DefaultApp::Explicit("org-kde-ark.desktop".into())
    );
    assert_eq!(
        default_app_for_mime_in("application/x-tar", None, &paths),
        DefaultApp::Explicit("kde4-my-app.desktop".into())
    );
}

#[test]
fn alias_normalization_and_superclass_inheritance_stop_before_octet_stream() {
    let env = TestEnv::new();
    let mime_dir = env.sys_data.join("mime");
    fs::create_dir_all(&mime_dir).expect("create mime dir");
    fs::write(
        mime_dir.join("aliases"),
        "application/x-zip-compressed application/zip\n",
    )
    .expect("write aliases");
    fs::write(
        mime_dir.join("subclasses"),
        "application/x-compressed-tar application/gzip\n\
         application/gzip application/octet-stream\n\
         application/x-7z-compressed application/octet-stream\n",
    )
    .expect("write subclasses");

    env.write_valid_app(&env.sys_data, "zip-app.desktop");
    env.write_valid_app(&env.sys_data, "gzip-app.desktop");
    env.write_valid_app(&env.sys_data, "hex-editor.desktop");
    env.write_mimeapps(
        &env.user_config.join("mimeapps.list"),
        "[Default Applications]\n\
         application/zip=zip-app.desktop;\n\
         application/gzip=gzip-app.desktop;\n\
         application/octet-stream=hex-editor.desktop;\n",
    );

    let db = MimeDatabase::from_directory(&env.sys_data);
    let paths = env.search_paths(&[]);

    assert_eq!(
        default_app_for_mime_in("application/x-zip-compressed", Some(&db), &paths),
        DefaultApp::Explicit("zip-app.desktop".into())
    );
    assert_eq!(
        default_app_for_mime_in("application/x-compressed-tar", Some(&db), &paths),
        DefaultApp::Explicit("gzip-app.desktop".into())
    );
    assert_eq!(
        default_app_for_mime_in("application/x-7z-compressed", Some(&db), &paths),
        DefaultApp::None
    );
    assert_eq!(
        default_app_for_mime_in("application/octet-stream", Some(&db), &paths),
        DefaultApp::Explicit("hex-editor.desktop".into())
    );
}

#[test]
fn higher_precedence_removed_association_and_hidden_desktop_entry_suppress_defaults() {
    let env = TestEnv::new();
    env.write_valid_app(&env.sys_data, "ark.desktop");
    env.write_valid_app(&env.sys_data, "masked.desktop");
    env.write_desktop(
        &env.user_data,
        "masked.desktop",
        "[Desktop Entry]\nType=Application\nName=Masked\nHidden=true\n",
    );
    env.write_mimeapps(
        &env.sys_config.join("mimeapps.list"),
        "[Default Applications]\n\
         application/zip=ark.desktop;\n\
         application/x-tar=masked.desktop;\n",
    );
    env.write_mimeapps(
        &env.user_config.join("mimeapps.list"),
        "[Removed Associations]\napplication/zip=ark.desktop;\n",
    );

    let paths = env.search_paths(&[]);
    assert_eq!(
        default_app_for_mime_in("application/zip", None, &paths),
        DefaultApp::None
    );
    assert_eq!(
        default_app_for_mime_in("application/x-tar", None, &paths),
        DefaultApp::None
    );

    // Same-file [Default Applications] still takes precedence over [Removed Associations].
    env.write_mimeapps(
        &env.user_config.join("mimeapps.list"),
        "[Default Applications]\napplication/zip=ark.desktop;\n\
         [Removed Associations]\napplication/zip=ark.desktop;\n",
    );
    assert_eq!(
        default_app_for_mime_in("application/zip", None, &paths),
        DefaultApp::Explicit("ark.desktop".into())
    );
}

#[test]
fn data_dir_applications_mimeapps_serves_as_fallback_after_config_dirs() {
    let env = TestEnv::new();
    env.write_valid_app(&env.sys_data, "from-data-home.desktop");
    env.write_valid_app(&env.sys_data, "from-data-sys.desktop");
    env.write_valid_app(&env.sys_data, "from-config-sys.desktop");

    env.write_mimeapps(
        &env.sys_data.join("applications/mimeapps.list"),
        "[Default Applications]\napplication/zip=from-data-sys.desktop;\n",
    );
    env.write_mimeapps(
        &env.user_data.join("applications/mimeapps.list"),
        "[Default Applications]\napplication/zip=from-data-home.desktop;\n",
    );
    let paths = env.search_paths(&[]);
    assert_eq!(
        default_app_for_mime_in("application/zip", None, &paths),
        DefaultApp::Explicit("from-data-home.desktop".into())
    );

    env.write_mimeapps(
        &env.sys_config.join("mimeapps.list"),
        "[Default Applications]\napplication/zip=from-config-sys.desktop;\n",
    );
    assert_eq!(
        default_app_for_mime_in("application/zip", None, &paths),
        DefaultApp::Explicit("from-config-sys.desktop".into())
    );
}

#[test]
fn is_app_and_is_none_or_app_helpers() {
    let gds_files = "io.github.GanDesktop.GdsFiles.desktop";
    let ark = "org.kde.ark.desktop";

    let none = DefaultApp::None;
    assert!(!none.is_app(gds_files));
    assert!(none.is_none_or_app(gds_files));

    let self_default = DefaultApp::Explicit(gds_files.to_owned());
    assert!(self_default.is_app(gds_files));
    assert!(self_default.is_none_or_app(gds_files));
    assert!(!self_default.is_app(ark));
    assert!(!self_default.is_none_or_app(ark));

    let other_default = DefaultApp::Explicit(ark.to_owned());
    assert!(!other_default.is_app(gds_files));
    assert!(!other_default.is_none_or_app(gds_files));
}

#[test]
fn invalid_desktop_ids_and_non_application_entries_are_rejected() {
    let env = TestEnv::new();
    env.write_desktop(
        &env.sys_data,
        "link.desktop",
        "[Desktop Entry]\nType=Link\nName=Site\nURL=https://example.com\n",
    );
    env.write_desktop(
        &env.sys_data,
        "missing-tryexec.desktop",
        "[Desktop Entry]\nType=Application\nName=Missing\nExec=true\nTryExec=/nonexistent/gds-test-bin\n",
    );
    env.write_mimeapps(
        &env.user_config.join("mimeapps.list"),
        "[Default Applications]\n\
         application/zip=../escape.desktop;link.desktop;missing-tryexec.desktop;\n",
    );

    assert_eq!(
        default_app_for_mime_in("application/zip", None, &env.search_paths(&[])),
        DefaultApp::None
    );
}
