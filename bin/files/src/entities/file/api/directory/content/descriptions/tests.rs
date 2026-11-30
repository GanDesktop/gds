use super::*;

#[test]
fn bcp47_matching_respects_script_and_region_across_languages() {
    let epub_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<mime-type xmlns="http://www.freedesktop.org/standards/shared-mime-info" type="application/epub+zip">
  <comment>Electronic book document</comment>
  <comment xml:lang="zh-Hant-TW">電子書文件</comment>
  <comment xml:lang="en-GB">Electronic book (UK)</comment>
  <comment xml:lang="ja">電子書籍</comment>
  <comment xml:lang="sr-Cyrl">Електронска књига</comment>
</mime-type>"#;
    let comments = parse_xml_comments(epub_xml);
    assert_eq!(comments.for_locale("zh-CN"), None);
    assert_eq!(comments.for_locale("zh-TW"), Some("電子書文件"));
    assert_eq!(
        comments.for_locale("en-US"),
        Some("Electronic book document")
    );
    assert_eq!(comments.for_locale("en-GB"), Some("Electronic book (UK)"));
    assert_eq!(comments.for_locale("ja-JP"), Some("電子書籍"));
    assert_eq!(comments.for_locale("sr-RS"), Some("Електронска књига"));
    assert_eq!(comments.for_locale("sr-Latn-RS"), None);
    assert_eq!(comments.default_english(), Some("Electronic book document"));

    let blender_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<mime-type xmlns="http://www.freedesktop.org/standards/shared-mime-info" type="application/x-blender">
  <comment>Blender scene</comment>
  <comment xml:lang="zh-Hant-TW">Blender 場景</comment>
  <comment xml:lang="zh-Hans-CN">Blender 场景</comment>
</mime-type>"#;
    let comments = parse_xml_comments(blender_xml);
    assert_eq!(
        comments.for_language(Language::Chinese),
        Some("Blender 场景")
    );
    assert_eq!(
        comments.for_language(Language::English),
        Some("Blender scene")
    );

    let underscore_xml = r#"<mime-type type="application/x-demo">
  <comment>Demo file</comment>
  <comment xml:lang="zh_CN">示例文件</comment>
</mime-type>"#;
    let comments = parse_xml_comments(underscore_xml);
    assert_eq!(comments.for_language(Language::Chinese), Some("示例文件"));

    // Unscripted Traditional Chinese candidate (`zh-TW`) must not match `zh-CN`.
    let unscripted_tw_xml = r#"<mime-type type="application/x-tw-only">
  <comment>TW only</comment>
  <comment xml:lang="zh-TW">僅繁體</comment>
</mime-type>"#;
    let comments = parse_xml_comments(unscripted_tw_xml);
    assert_eq!(comments.for_locale("zh-CN"), None);
    assert_eq!(comments.for_locale("zh-Hant-TW"), Some("僅繁體"));
}

#[test]
fn store_respects_xdg_directory_precedence_and_fills_missing_slots() {
    let user = tempfile::tempdir().expect("user XDG dir");
    let sys = tempfile::tempdir().expect("system XDG dir");
    let user_app = user.path().join("application");
    let sys_app = sys.path().join("application");
    fs::create_dir_all(&user_app).expect("create user app dir");
    fs::create_dir_all(&sys_app).expect("create sys app dir");

    fs::write(
        user_app.join("x-blender.xml"),
        r#"<mime-type type="application/x-blender"><comment>Custom Blender</comment></mime-type>"#,
    )
    .expect("write user override");
    fs::write(
        sys_app.join("x-blender.xml"),
        r#"<mime-type type="application/x-blender">
  <comment>Blender scene</comment>
  <comment xml:lang="zh-Hans-CN">Blender 场景</comment>
</mime-type>"#,
    )
    .expect("write system xml");

    let store = DescriptionStore::new(vec![user.path().to_path_buf(), sys.path().to_path_buf()]);
    assert_eq!(store.cached("application/x-blender"), None);
    assert!(store.preload_one("application/x-blender"));
    assert!(!store.preload_one("application/x-blender"));

    let loaded = store
        .cached("application/x-blender")
        .expect("cached after preload");
    assert_eq!(
        loaded.for_language(Language::English),
        Some("Custom Blender")
    );
    assert_eq!(loaded.for_language(Language::Chinese), Some("Blender 场景"));
}

#[test]
fn xml_cache_bounds_positive_and_missing_entries_together() {
    let dir = tempfile::tempdir().expect("create description fixture");
    fs::create_dir(dir.path().join("text")).expect("create MIME folder");
    fs::write(
        dir.path().join("text/plain.xml"),
        "<mime-type><comment>Plain text</comment></mime-type>",
    )
    .expect("write XML");
    let store = DescriptionStore::new(vec![dir.path().to_path_buf()]);
    for i in 0..super::MAX_DESCRIPTIONS {
        assert!(store.preload_one(&format!("application/x-fixture-{i}")));
    }
    assert!(store.preload_one("text/plain"));
    assert_eq!(
        store
            .cached("text/plain")
            .expect("cached XML")
            .default_english(),
        Some("Plain text")
    );
    assert!(!store.is_cached("application/x-fixture-0"));
    assert_eq!(
        store.cache.read().expect("read cache").entries.len(),
        super::MAX_DESCRIPTIONS
    );
}
