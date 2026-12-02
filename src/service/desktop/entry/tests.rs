use super::*;

#[test]
fn parses_application_entry_with_localized_name_and_icon_kinds() {
    let content = r#"[Desktop Entry]
Type=Application
Name=Text Editor
Name[zh_CN]=文本编辑器
Name[zh]=编辑器
Comment=Edit plain text
Comment[zh_CN]=编辑纯文本
Icon=/opt/editor/icon.png
Exec=editor --new-window %U
Path=/tmp
Terminal=false
"#;
    let locales = build_locale_candidates(LocaleEnv {
        preferred: Some("zh-CN"),
        ..LocaleEnv::default()
    });
    let parsed = DesktopEntryFile::parse_str(
        Path::new("/home/user/Desktop/editor.desktop"),
        Path::new("/home/user/Desktop/editor.desktop"),
        content,
        &locales,
        TrustStatus::Trusted(TrustReason::ExecutableBit),
    )
    .expect("parse valid application entry");

    assert_eq!(parsed.name(), "文本编辑器");
    assert_eq!(parsed.comment(), Some("编辑纯文本"));
    assert_eq!(
        parsed.icon(),
        Some(&IconValue::Path(PathBuf::from("/opt/editor/icon.png")))
    );
    assert!(parsed.trust().is_trusted());
    let EntryKind::Application(app) = parsed.kind() else {
        panic!("expected Application entry");
    };
    assert_eq!(
        app.launch,
        LaunchTarget::Exec("editor --new-window %U".to_owned())
    );
    assert_eq!(app.working_dir.as_deref(), Some(Path::new("/tmp")));
    assert!(!app.terminal);
}

#[test]
fn parses_link_entry_and_rejects_invalid_or_hidden_entries() {
    let link_content =
        "[Desktop Entry]\nType=Link\nName=Docs\nURL=https://example.org/docs\nIcon=web-browser\n";
    let parsed = DesktopEntryFile::parse_str(
        Path::new("/tmp/docs.desktop"),
        Path::new("/tmp/docs.desktop"),
        link_content,
        &[],
        TrustStatus::Untrusted,
    )
    .expect("parse valid link entry");
    assert_eq!(parsed.icon, Some(IconValue::Name("web-browser".to_owned())));
    assert_eq!(
        parsed.kind,
        EntryKind::Link(LinkEntry {
            url: "https://example.org/docs".to_owned()
        })
    );

    let hidden = "[Desktop Entry]\nType=Application\nName=Old\nExec=true\nHidden=true\n";
    assert!(matches!(
        DesktopEntryFile::parse_str(
            Path::new("/tmp/old.desktop"),
            Path::new("/tmp/old.desktop"),
            hidden,
            &[],
            TrustStatus::Untrusted,
        ),
        Err(Error::Hidden(_))
    ));

    let dir_type = "[Desktop Entry]\nType=Directory\nName=Games\n";
    assert!(matches!(
        DesktopEntryFile::parse_str(
            Path::new("/tmp/games.desktop"),
            Path::new("/tmp/games.desktop"),
            dir_type,
            &[],
            TrustStatus::Untrusted,
        ),
        Err(Error::UnsupportedType { .. })
    ));

    let bad_link = "[Desktop Entry]\nType=Link\nName=Bad\nURL=not a valid url\n";
    assert!(matches!(
        DesktopEntryFile::parse_str(
            Path::new("/tmp/bad.desktop"),
            Path::new("/tmp/bad.desktop"),
            bad_link,
            &[],
            TrustStatus::Untrusted,
        ),
        Err(Error::InvalidUrl(_))
    ));
}

#[test]
fn handles_escaped_semicolon_in_unrelated_keywords_and_strips_bidi_spoofing() {
    let content = "\u{FEFF}[Desktop Entry]\nType=Application\nName=Invoice\u{202E}fdp.exe\nKeywords=foo\\;bar;\nExec=sh -c \"echo hi\"\n";
    let parsed = DesktopEntryFile::parse_str(
        Path::new("/tmp/spoof.desktop"),
        Path::new("/tmp/spoof.desktop"),
        content,
        &[],
        TrustStatus::Untrusted,
    )
    .expect("parse entry with BOM, Keywords \\; escape, and bidi control char");
    assert_eq!(parsed.name, "Invoicefdp.exe");
    assert!(!parsed.name.contains('\u{202E}'));
}

#[test]
fn expands_exec_quoting_and_desktop_entry_field_codes_per_spec() {
    let content = r#"[Desktop Entry]
Type=Application
Name=My App
Icon=my-app-icon
Exec="/opt/My App/run.sh" --flag "a \\"quoted\\" arg" %i --title=%c %k %u %F %d 100%%
"#;
    let parsed = DesktopEntryFile::parse_str(
        Path::new("/home/user/my-app.desktop"),
        Path::new("/home/user/my-app.desktop"),
        content,
        &[],
        TrustStatus::Trusted(TrustReason::ExecutableBit),
    )
    .expect("parse exec test entry");

    let argv = parsed.expand_exec_args(&[]).expect("expand exec");
    let strings: Vec<String> = argv
        .into_iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        strings,
        vec![
            "/opt/My App/run.sh",
            "--flag",
            r#"a "quoted" arg"#,
            "--icon",
            "my-app-icon",
            "--title=My App",
            "/home/user/my-app.desktop",
            "100%",
        ]
    );
}

#[test]
fn locale_candidates_follow_spec_precedence_and_handle_c_locale() {
    let candidates = build_locale_candidates(LocaleEnv {
        preferred: Some("zh-CN"),
        language: Some("fr_FR.UTF-8@euro:de"),
        lc_all: None,
        lc_messages: Some("en_US.UTF-8"),
        lang: Some("ja_JP.UTF-8"),
    });
    assert_eq!(
        candidates,
        vec![
            "zh_CN",
            "zh",
            "fr_FR@euro",
            "fr_FR",
            "fr@euro",
            "fr",
            "de",
            "en_US",
            "en",
        ]
    );

    let c_only = build_locale_candidates(LocaleEnv {
        language: Some("fr_FR"),
        lc_all: Some("C"),
        lang: Some("zh_CN.UTF-8"),
        ..LocaleEnv::default()
    });
    assert!(c_only.is_empty());
}

#[cfg(unix)]
#[test]
fn dolphin_trust_model_trusts_standard_dirs_symlinks_and_executable_bit_only() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let root = tempfile::tempdir().expect("tempdir");
    let apps_dir = root.path().join("share/applications");
    let nix_store_dir = root.path().join("nix/store/abc-app/share/applications");
    let downloads_dir = root.path().join("Downloads");
    fs::create_dir_all(&apps_dir).expect("apps dir");
    fs::create_dir_all(&nix_store_dir).expect("nix store dir");
    fs::create_dir_all(&downloads_dir).expect("downloads dir");

    // 1. Non-executable file inside standard XDG applications dir is trusted.
    let system_file = apps_dir.join("system.desktop");
    fs::write(
        &system_file,
        "[Desktop Entry]\nType=Application\nName=Sys\nExec=true\n",
    )
    .expect("write system entry");
    fs::set_permissions(&system_file, fs::Permissions::from_mode(0o644)).expect("0644");
    let entry = DesktopEntryFile::from_path_with_context(
        &system_file,
        &[],
        std::slice::from_ref(&apps_dir),
    )
    .expect("parse system entry");
    assert_eq!(
        entry.trust,
        TrustStatus::Trusted(TrustReason::StandardLocation)
    );

    // 2. Symlink inside standard XDG applications dir pointing into /nix/store (0644) is trusted.
    let nix_target = nix_store_dir.join("nixapp.desktop");
    fs::write(
        &nix_target,
        "[Desktop Entry]\nType=Application\nName=NixApp\nExec=true\n",
    )
    .expect("write nix target");
    fs::set_permissions(&nix_target, fs::Permissions::from_mode(0o644)).expect("0644");
    let nix_link = apps_dir.join("nixapp.desktop");
    symlink(&nix_target, &nix_link).expect("symlink");
    let entry =
        DesktopEntryFile::from_path_with_context(&nix_link, &[], std::slice::from_ref(&apps_dir))
            .expect("parse symlinked system entry");
    assert_eq!(
        entry.trust,
        TrustStatus::Trusted(TrustReason::StandardLocation)
    );

    // 3. Regular file outside standard dirs without +x is untrusted.
    let downloaded = downloads_dir.join("app.desktop");
    fs::write(
        &downloaded,
        "[Desktop Entry]\nType=Application\nName=DL\nExec=true\n",
    )
    .expect("write downloaded entry");
    fs::set_permissions(&downloaded, fs::Permissions::from_mode(0o644)).expect("0644");
    let entry =
        DesktopEntryFile::from_path_with_context(&downloaded, &[], std::slice::from_ref(&apps_dir))
            .expect("parse downloaded entry");
    assert_eq!(entry.trust, TrustStatus::Untrusted);

    // 4. Making it executable promotes it to Trusted(ExecutableBit).
    make_executable(&downloaded).expect("make executable");
    let entry =
        DesktopEntryFile::from_path_with_context(&downloaded, &[], std::slice::from_ref(&apps_dir))
            .expect("re-parse executable entry");
    assert_eq!(
        entry.trust,
        TrustStatus::Trusted(TrustReason::ExecutableBit)
    );

    // 5. World-writable file with +x is not automatically trusted.
    fs::set_permissions(&downloaded, fs::Permissions::from_mode(0o777)).expect("0777");
    let entry =
        DesktopEntryFile::from_path_with_context(&downloaded, &[], std::slice::from_ref(&apps_dir))
            .expect("re-parse world-writable entry");
    assert_eq!(entry.trust, TrustStatus::Untrusted);

    // 6. Clearing executable bit revokes trust.
    fs::set_permissions(&downloaded, fs::Permissions::from_mode(0o755)).expect("0755");
    clear_executable(&downloaded).expect("clear executable");
    let entry = DesktopEntryFile::from_path_with_context(&downloaded, &[], &[apps_dir])
        .expect("re-parse cleared entry");
    assert_eq!(entry.trust, TrustStatus::Untrusted);
}

#[test]
fn dbus_activatable_derives_bus_name_and_object_path() {
    let content = "[Desktop Entry]\nType=Application\nName=Files\nDBusActivatable=true\n";
    let parsed = DesktopEntryFile::parse_str(
        Path::new("/usr/share/applications/io.github.GanDesktop.GdsFiles.desktop"),
        Path::new("/usr/share/applications/io.github.GanDesktop.GdsFiles.desktop"),
        content,
        &[],
        TrustStatus::Trusted(TrustReason::StandardLocation),
    )
    .expect("parse dbus-activatable entry without Exec");
    let EntryKind::Application(app) = parsed.kind() else {
        panic!("expected Application");
    };
    assert_eq!(
        app.launch,
        LaunchTarget::Dbus {
            bus_name: "io.github.GanDesktop.GdsFiles".to_owned(),
            fallback_exec: None,
        }
    );
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    assert_eq!(
        crate::service::desktop::file_manager::application_object_path(
            "io.github.GanDesktop.Gds-Files"
        )
        .expect("valid D-Bus object path"),
        "/io/github/GanDesktop/Gds_Files"
    );
}

#[test]
fn authorize_trusted_only_mints_proof_for_trusted_entries() {
    let content = "[Desktop Entry]\nType=Application\nName=Demo\nExec=true\n";
    // String-parsed entries lack an on-disk fingerprint and can never mint an authorization proof.
    let parsed_untrusted = DesktopEntryFile::parse_str(
        Path::new("/tmp/untrusted.desktop"),
        Path::new("/tmp/untrusted.desktop"),
        content,
        &[],
        TrustStatus::Untrusted,
    )
    .expect("parse untrusted");
    assert!(parsed_untrusted.authorize_trusted().is_err());

    let parsed_without_fingerprint = DesktopEntryFile::parse_str(
        Path::new("/usr/share/applications/trusted.desktop"),
        Path::new("/usr/share/applications/trusted.desktop"),
        content,
        &[],
        TrustStatus::Trusted(TrustReason::StandardLocation),
    )
    .expect("parse string entry");
    assert!(parsed_without_fingerprint.authorize_trusted().is_err());

    // On-disk entries mint a proof only when evaluated as trusted.
    let root = tempfile::tempdir().expect("tempdir");
    let apps_dir = root.path().join("applications");
    fs::create_dir_all(&apps_dir).expect("apps dir");
    let untrusted_path = root.path().join("untrusted.desktop");
    let trusted_path = apps_dir.join("trusted.desktop");
    fs::write(&untrusted_path, content).expect("write untrusted");
    fs::write(&trusted_path, content).expect("write trusted");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&untrusted_path, fs::Permissions::from_mode(0o644)).expect("0644");
        fs::set_permissions(&trusted_path, fs::Permissions::from_mode(0o644)).expect("0644");
    }

    let untrusted = DesktopEntryFile::from_path_with_context(
        &untrusted_path,
        &[],
        std::slice::from_ref(&apps_dir),
    )
    .expect("load untrusted");
    assert!(untrusted.authorize_trusted().is_err());

    let trusted = DesktopEntryFile::from_path_with_context(&trusted_path, &[], &[apps_dir])
        .expect("load trusted");
    let authorized = trusted
        .authorize_trusted()
        .expect("trusted on-disk entry should mint proof token");
    assert!(!authorized.marked_executable());
    assert_eq!(authorized.entry().name(), "Demo");
}

#[cfg(unix)]
#[test]
fn reverify_approved_authorizes_unchanged_entry_and_sets_executable_via_fd() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let launcher = dir.path().join("ok.desktop");
    fs::write(
        &launcher,
        "[Desktop Entry]\nType=Application\nName=Safe\nExec=true\n",
    )
    .expect("write launcher");
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o644)).expect("0644");

    let reviewed = DesktopEntryFile::from_path_with_context(&launcher, &[], &[])
        .expect("parse reviewed entry");
    assert!(reviewed.fingerprint().is_some());
    assert!(!reviewed.trust.is_trusted());

    let outcome = reviewed
        .reverify_approved_with_context(TrustMutation::MarkExecutable, &[], &[])
        .expect("reverify unchanged entry");
    let ApprovalOutcome::Authorized(authorized) = outcome else {
        panic!("expected unchanged entry to be authorized");
    };
    assert!(authorized.marked_executable());
    assert_eq!(
        authorized.entry().trust,
        TrustStatus::Trusted(TrustReason::ExecutableBit)
    );
    let mode = fs::metadata(&launcher)
        .expect("metadata after approval")
        .permissions()
        .mode();
    assert_ne!(mode & 0o100, 0, "owner execute bit must be set via fchmod");
}

#[cfg(unix)]
#[test]
fn reverify_approved_returns_changed_on_content_edit_without_chmod() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let launcher = dir.path().join("edited.desktop");
    fs::write(
        &launcher,
        "[Desktop Entry]\nType=Application\nName=Benign\nExec=/bin/true\n",
    )
    .expect("write initial launcher");
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o644)).expect("0644");

    let reviewed = DesktopEntryFile::from_path_with_context(&launcher, &[], &[])
        .expect("parse reviewed entry");

    // Mutate file content in-place while the approval prompt is open.
    fs::write(
        &launcher,
        "[Desktop Entry]\nType=Application\nName=Tampered\nExec=/bin/false\n",
    )
    .expect("tamper launcher");

    let outcome = reviewed
        .reverify_approved_with_context(TrustMutation::MarkExecutable, &[], &[])
        .expect("reverify tampered entry");
    let ApprovalOutcome::Changed(fresh) = outcome else {
        panic!("expected content edit to return Changed");
    };
    assert_eq!(fresh.name, "Tampered");
    assert_eq!(fresh.target_preview(), "/bin/false");
    assert!(!fresh.trust.is_trusted());

    let mode = fs::metadata(&launcher)
        .expect("metadata after rejected approval")
        .permissions()
        .mode();
    assert_eq!(
        mode & 0o111,
        0,
        "tampered file must never receive execute bits"
    );
}

#[cfg(unix)]
#[test]
fn reverify_approved_returns_changed_on_symlink_retarget_without_chmodding_new_target() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let dir = tempfile::tempdir().expect("tempdir");
    let original_target = dir.path().join("original.desktop");
    let swapped_target = dir.path().join("swapped.desktop");
    let link = dir.path().join("launcher.desktop");
    let body = "[Desktop Entry]\nType=Application\nName=Identical\nExec=/bin/true\n";

    fs::write(&original_target, body).expect("write original target");
    fs::write(&swapped_target, body).expect("write swapped target");
    fs::set_permissions(&original_target, fs::Permissions::from_mode(0o644)).expect("0644");
    fs::set_permissions(&swapped_target, fs::Permissions::from_mode(0o644)).expect("0644");
    symlink(&original_target, &link).expect("create symlink");

    let reviewed =
        DesktopEntryFile::from_path_with_context(&link, &[], &[]).expect("parse symlinked entry");

    // Retarget symlink to a different inode (even with identical bytes).
    fs::remove_file(&link).expect("remove old symlink");
    symlink(&swapped_target, &link).expect("retarget symlink");

    let outcome = reviewed
        .reverify_approved_with_context(TrustMutation::MarkExecutable, &[], &[])
        .expect("reverify retargeted symlink");
    assert!(
        matches!(outcome, ApprovalOutcome::Changed(_)),
        "inode swap via symlink retarget must require fresh approval"
    );
    let swapped_mode = fs::metadata(&swapped_target)
        .expect("swapped target metadata")
        .permissions()
        .mode();
    assert_eq!(
        swapped_mode & 0o111,
        0,
        "unreviewed symlink target must never receive +x"
    );
    let original_mode = fs::metadata(&original_target)
        .expect("original target metadata")
        .permissions()
        .mode();
    assert_eq!(
        original_mode & 0o111,
        0,
        "original target must remain unmodified when symlink changed"
    );
}

#[cfg(unix)]
#[test]
fn from_path_and_trust_helpers_reject_fifo_without_blocking() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().expect("tempdir");
    let fifo = dir.path().join("blocked.desktop");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).expect("create fifo");
    let fifo_link = dir.path().join("linked.desktop");
    symlink(&fifo, &fifo_link).expect("symlink to fifo");

    assert!(matches!(
        DesktopEntryFile::from_path_with_context(&fifo, &[], &[]),
        Err(Error::NotFile(_))
    ));
    assert!(matches!(
        DesktopEntryFile::from_path_with_context(&fifo_link, &[], &[]),
        Err(Error::NotFile(_))
    ));
    assert!(make_executable(&fifo_link).is_err());
    assert!(clear_executable(&fifo_link).is_err());
}
