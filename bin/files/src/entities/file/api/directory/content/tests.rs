use super::*;
use std::fs;

fn text_fixture_database() -> (tempfile::TempDir, MimeDatabase) {
    let root = tempfile::tempdir().expect("create MIME test directory");
    let mime = root.path().join("mime");
    fs::create_dir(&mime).expect("create mime subdirectory");
    fs::write(
        mime.join("globs2"),
        "50:text/rust:*.rs\n\
         50:image/png:*.png\n\
         50:image/jpeg:*.jpg\n\
         50:application/vnd.oasis.opendocument.spreadsheet-template:*.ots\n\
         50:application/x-compressed-tar:*.tar.gz\n\
         50:application/gzip:*.gz\n\
         50:image/x-test-png:*.alias\n\
         50:text/x-makefile:Makefile\n\
         50:application/json:*.json\n\
         50:application/schema+json:*.json\n\
         50:audio/ogg:*.ogg\n\
         50:video/ogg:*.ogg\n\
         50:audio/x-vorbis+ogg:*.ogg\n\
         50:video/x-theora+ogg:*.ogg\n\
         50:application/msword-template:*.dot\n\
         50:text/vnd.graphviz:*.dot\n",
    )
    .expect("write globs2 fixture");
    fs::write(mime.join("aliases"), "image/x-test-png image/png\n").expect("write aliases fixture");
    fs::write(
        mime.join("subclasses"),
        "application/schema+json application/json\n\
         application/json text/plain\n\
         audio/x-vorbis+ogg audio/ogg\n\
         video/x-theora+ogg video/ogg\n\
         audio/ogg application/ogg\n\
         video/ogg application/ogg\n\
         text/vnd.graphviz text/plain\n",
    )
    .expect("write subclasses fixture");
    fs::write(
        mime.join("generic-icons"),
        "application/vnd.oasis.opendocument.spreadsheet-template:x-office-spreadsheet\n\
         application/x-compressed-tar:package-x-generic\n\
         application/json:text-x-script\n\
         application/ogg:video-x-generic\n",
    )
    .expect("write generic-icons fixture");
    // Minimal shared-mime-info magic file: priority, MIME, offset, length, bytes.
    fs::write(
        mime.join("magic"),
        b"MIME-Magic\0\n\
          [80:image/png]\n>0=\0\x08\x89PNG\r\n\x1a\n\n\
          [60:audio/x-vorbis+ogg]\n>0=\0\x04OggS\n1>28=\0\x07\x01vorbis\n\
          [60:video/x-theora+ogg]\n>0=\0\x04OggS\n1>28=\0\x07\x80theora\n\
          [50:application/zip]\n>0=\0\x04PK\x03\x04\n",
    )
    .expect("write magic fixture");
    let db = MimeDatabase::from_directory(root.path());
    (root, db)
}

#[test]
fn unique_compound_and_alias_matches_resolve_without_opening_files() {
    let (_db_dir, db) = text_fixture_database();
    let root = tempfile::tempdir().expect("create fixture directory");
    let missing = root.path().join("missing-unopened");

    let rs = detect_with_database(&db, OsStr::new("main.rs"), &missing)
        .expect("rust should detect from filename");
    assert_eq!(rs.category, ContentCategory::Code);
    assert_eq!(rs.mime.as_deref(), Some("text/rust"));
    assert!(rs.text_previewable);

    let makefile = detect_with_database(&db, OsStr::new("Makefile"), &missing)
        .expect("Makefile should detect from literal name");
    assert_eq!(makefile.category, ContentCategory::Code);
    assert_eq!(makefile.mime.as_deref(), Some("text/x-makefile"));

    let alias = detect_with_database(&db, OsStr::new("picture.alias"), &missing)
        .expect("alias should normalize to image/png");
    assert_eq!(alias.category, ContentCategory::Image);
    assert_eq!(alias.mime.as_deref(), Some("image/png"));

    let ots = detect_with_database(&db, OsStr::new("template.ots"), &missing)
        .expect("ots should detect via generic-icons");
    assert_eq!(ots.category, ContentCategory::Document);
    assert_eq!(
        ots.mime.as_deref(),
        Some("application/vnd.oasis.opendocument.spreadsheet-template")
    );
    assert!(!ots.text_previewable);

    let tar_gz = detect_with_database(&db, OsStr::new("bundle.tar.gz"), &missing)
        .expect("compound extension should win over .gz");
    assert_eq!(tar_gz.category, ContentCategory::Archive);
    assert_eq!(tar_gz.mime.as_deref(), Some("application/x-compressed-tar"));
}

#[test]
fn parent_subclass_globs_and_linguist_extensions_stay_on_zero_io_fast_path() {
    let (_db_dir, db) = text_fixture_database();

    // `.json` has `application/json` + subclass `application/schema+json`: collapses without enrich.
    let FilenameClassification::Resolved(json) =
        classify_filename_with_database(&db, OsStr::new("config.json"))
    else {
        panic!(".json must resolve on zero-I/O fast path");
    };
    assert_eq!(json.category, ContentCategory::Text);
    assert_eq!(json.mime.as_deref(), Some("application/json"));
    assert!(json.text_previewable);

    // `.zig` and `.nix` are absent from the MIME fixture; Linguist resolves them with zero I/O.
    let FilenameClassification::Resolved(zig) =
        classify_filename_with_database(&db, OsStr::new("main.zig"))
    else {
        panic!(".zig must resolve via Linguist without enrich");
    };
    assert_eq!(zig.category, ContentCategory::Code);
    assert_eq!(zig.code_language.as_deref(), Some("Zig"));
    assert_eq!(zig.mime, None);
    assert_eq!(zig.source, DetectionSource::Linguist);

    let FilenameClassification::Resolved(nix) =
        classify_filename_with_database(&db, OsStr::new("flake.nix"))
    else {
        panic!(".nix must resolve via Linguist without enrich");
    };
    assert_eq!(nix.category, ContentCategory::Code);
    assert_eq!(nix.code_language.as_deref(), Some("Nix"));
}

#[test]
fn ambiguous_ogg_and_dot_fixtures_disambiguate_when_probed() {
    let (_db_dir, db) = text_fixture_database();
    let root = tempfile::tempdir().expect("create fixture directory");

    // Filename-only marks `.ogg` as Ambiguous with deterministic shared-parent convergence.
    let FilenameClassification::Ambiguous(fallback) =
        classify_filename_with_database(&db, OsStr::new("clip.ogg"))
    else {
        panic!(".ogg must be marked Ambiguous before probing");
    };
    assert_eq!(fallback.mime.as_deref(), Some("application/ogg"));

    // Vorbis audio header resolves to Audio.
    let mut vorbis = vec![0u8; 40];
    vorbis[..4].copy_from_slice(b"OggS");
    vorbis[28..35].copy_from_slice(b"\x01vorbis");
    let audio_path = root.path().join("track.ogg");
    fs::write(&audio_path, &vorbis).expect("write vorbis fixture");
    let audio = probe_content_with_database(&db, OsStr::new("track.ogg"), &audio_path)
        .expect("probe vorbis ogg");
    assert_eq!(audio.category, ContentCategory::Audio);
    assert_eq!(audio.mime.as_deref(), Some("audio/x-vorbis+ogg"));

    // Theora video header resolves to Video.
    let mut theora = vec![0u8; 40];
    theora[..4].copy_from_slice(b"OggS");
    theora[28..35].copy_from_slice(b"\x80theora");
    let video_path = root.path().join("movie.ogg");
    fs::write(&video_path, &theora).expect("write theora fixture");
    let video = probe_content_with_database(&db, OsStr::new("movie.ogg"), &video_path)
        .expect("probe theora ogg");
    assert_eq!(video.category, ContentCategory::Video);
    assert_eq!(video.mime.as_deref(), Some("video/x-theora+ogg"));

    // `.dot` with plain-text Graphviz content resolves via text/binary heuristic disambiguation.
    let dot_path = root.path().join("graph.dot");
    fs::write(&dot_path, b"digraph G { a -> b; }\n").expect("write graphviz fixture");
    let dot = probe_content_with_database(&db, OsStr::new("graph.dot"), &dot_path)
        .expect("probe dot file");
    assert_eq!(dot.mime.as_deref(), Some("text/vnd.graphviz"));
}

#[test]
fn recognized_names_take_precedence_over_file_headers() {
    let (_db_dir, db) = text_fixture_database();
    let root = tempfile::tempdir().expect("create fixture directory");
    let path = root.path().join("sample");
    fs::write(&path, b"\x89PNG\r\n\x1a\nrest").expect("write sample header");

    let jpg = detect_with_database(&db, OsStr::new("picture.jpg"), &path).expect("detect jpg");
    assert_eq!(jpg.category, ContentCategory::Image);
    assert_eq!(jpg.mime.as_deref(), Some("image/jpeg"));
}

#[test]
fn unknown_names_fall_back_to_magic_and_heuristics() {
    let (_db_dir, db) = text_fixture_database();
    let root = tempfile::tempdir().expect("create fixture directory");
    let path = root.path().join("sample");

    // Missing file returns None.
    assert!(detect_with_database(&db, OsStr::new("unknown"), &path).is_none());

    // Magic header match.
    fs::write(&path, b"\x89PNG\r\n\x1a\nrest").expect("write PNG header");
    let png = detect_with_database(&db, OsStr::new("no-extension"), &path).expect("sniff png");
    assert_eq!(png.category, ContentCategory::Image);
    assert_eq!(png.mime.as_deref(), Some("image/png"));
    assert_eq!(png.source, DetectionSource::Magic);

    // Empty unmatched file -> application/x-zerosize heuristic.
    fs::write(&path, b"").expect("write empty file");
    let empty = detect_with_database(&db, OsStr::new("unknown"), &path).expect("detect empty");
    assert_eq!(empty.category, ContentCategory::Text);
    assert_eq!(empty.mime.as_deref(), Some("application/x-zerosize"));
    assert_eq!(empty.source, DetectionSource::Heuristic);
    assert!(empty.text_previewable);

    // Empty file with recognized extension still uses its filename MIME.
    let empty_rs =
        detect_with_database(&db, OsStr::new("empty.rs"), &path).expect("detect empty rust");
    assert_eq!(empty_rs.category, ContentCategory::Code);
    assert_eq!(empty_rs.mime.as_deref(), Some("text/rust"));
    assert_eq!(empty_rs.source, DetectionSource::Filename);

    // Plain text -> text/plain heuristic.
    fs::write(&path, b"plain text").expect("write text file");
    let text = detect_with_database(&db, OsStr::new("notes.foo"), &path).expect("detect text");
    assert_eq!(text.category, ContentCategory::Text);
    assert_eq!(text.mime.as_deref(), Some("text/plain"));
    assert_eq!(text.source, DetectionSource::Heuristic);

    // Binary bytes -> application/octet-stream heuristic.
    fs::write(&path, b"\0\xff\0\xff").expect("write binary file");
    let bin = detect_with_database(&db, OsStr::new("data.bar"), &path).expect("detect binary");
    assert_eq!(bin.category, ContentCategory::Binary);
    assert_eq!(bin.mime.as_deref(), Some("application/octet-stream"));
    assert_eq!(bin.source, DetectionSource::Heuristic);
}

#[test]
fn content_reads_remain_bounded() {
    let root = tempfile::tempdir().expect("create fixture directory");
    let path = root.path().join("large-file");
    fs::write(&path, vec![b'a'; HEADER_LEN as usize + 1024]).expect("write large file");
    assert_eq!(
        read_header(&path).expect("read bounded header").len(),
        HEADER_LEN as usize
    );
}

#[test]
#[ignore = "requires the shared-mime-info database with Ogg Vorbis/Theora magic rules"]
fn installed_mime_database_drives_directory_enrichment_and_preview() {
    assert!(
        !MimeDatabase::from_xdg().mime_dirs().is_empty(),
        "install shared-mime-info"
    );
    let root = tempfile::tempdir().expect("create fixture directory");
    // `.ots` uses Document category but must NOT trigger plain-text preview.
    let ots_path = root.path().join("template.ots");
    fs::write(&ots_path, b"").expect("write ODS template fixture");
    let ots_entry =
        crate::entities::file::directory::Entry::inspect(&ots_path).expect("inspect ots");
    assert_eq!(
        ots_entry.inspection_source().kind,
        gds::service::file_inspection::Kind::Other
    );

    // `.ogg` fixtures in a directory snapshot are marked for enrichment while `.json`/`.zig` are not.
    let json_path = root.path().join("config.json");
    let zig_path = root.path().join("main.zig");
    let ogg_audio_path = root.path().join("voice.ogg");
    let ogg_video_path = root.path().join("clip.ogg");
    fs::write(&json_path, b"{}").expect("write json");
    fs::write(&zig_path, b"pub fn main() void {}\n").expect("write zig");
    let mut vorbis = vec![0u8; 40];
    vorbis[..4].copy_from_slice(b"OggS");
    vorbis[28..35].copy_from_slice(b"\x01vorbis");
    fs::write(&ogg_audio_path, &vorbis).expect("write vorbis ogg");
    let mut theora = vec![0u8; 40];
    theora[..4].copy_from_slice(b"OggS");
    theora[28..35].copy_from_slice(b"\x80theora");
    fs::write(&ogg_video_path, &theora).expect("write theora ogg");

    let cancel = tokio_util::sync::CancellationToken::new();
    let snap = crate::entities::file::directory::read_directory_base_in(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        root.path(),
        crate::entities::file::directory::ReadOptions::default(),
        &cancel,
    )
    .expect("read base snapshot");
    let content_need = crate::entities::file::directory::EnrichmentNeed {
        content: true,
        ..Default::default()
    };
    assert!(
        !snap
            .entry_for_path(&json_path)
            .expect("json")
            .needs_enrichment(content_need)
    );
    assert!(
        !snap
            .entry_for_path(&zig_path)
            .expect("zig")
            .needs_enrichment(content_need)
    );
    let ogg_audio_base = snap.entry_for_path(&ogg_audio_path).expect("ogg audio");
    let ogg_video_base = snap.entry_for_path(&ogg_video_path).expect("ogg video");
    assert!(ogg_audio_base.needs_enrichment(content_need));
    assert!(ogg_video_base.needs_enrichment(content_need));

    let probed = crate::entities::file::directory::probe_batch(
        &[ogg_audio_base.clone(), ogg_video_base.clone()],
        content_need,
        &cancel,
    )
    .expect("probe ogg batch");
    assert_eq!(
        probed[0].details.content.as_ref().map(|c| c.category),
        Some(ContentCategory::Audio)
    );
    assert_eq!(
        probed[1].details.content.as_ref().map(|c| c.category),
        Some(ContentCategory::Video)
    );
}

#[test]
fn subclass_excludes_non_streamable_inodes_and_picker_shares_case_sensitive_rules() {
    let base = tempfile::tempdir().expect("create temp XDG dir");
    let mime_dir = base.path().join("mime");
    fs::create_dir_all(&mime_dir).expect("create mime dir");
    fs::write(mime_dir.join("globs2"), "60:text/x-kind:ExactName:cs\n").expect("write globs2");
    fs::write(
        mime_dir.join("subclasses"),
        "application/x-special-text text/plain\n",
    )
    .expect("write subclasses");

    let db = MimeDatabase::from_directory(base.path());

    // Per freedesktop spec, non-streamable `inode/*` types are not subclasses of `application/octet-stream`.
    assert!(!db.is_subclass("inode/directory", "application/octet-stream"));
    assert!(!db.is_subclass("inode/blockdevice", "application/octet-stream"));
    assert!(db.is_subclass("inode/directory", "inode/directory"));
    assert!(db.is_subclass("inode/directory", "inode/*"));
    assert!(db.is_subclass("inode/directory", "*/*"));
    assert!(db.is_subclass("text/plain", "application/octet-stream"));
    assert!(db.is_subclass("application/x-special-text", "text/*"));

    // Both directory filename classification and picker MIME filtering enforce case-sensitive literal rules.
    assert!(matches!(
        classify_filename_with_database(&db, OsStr::new("ExactName")),
        FilenameClassification::Resolved(content) if content.mime.as_deref() == Some("text/x-kind")
    ));
    assert!(matches!(
        classify_filename_with_database(&db, OsStr::new("exactname")),
        FilenameClassification::Unmatched
    ));
    assert!(matches_mime_filter_with_database(
        &db,
        OsStr::new("ExactName"),
        None,
        ["text/x-kind"],
    ));
    assert!(matches_mime_filter_with_database(
        &db,
        OsStr::new("ExactName"),
        None,
        ["text/plain"],
    ));
    assert!(!matches_mime_filter_with_database(
        &db,
        OsStr::new("exactname"),
        None,
        ["text/x-kind"],
    ));
    // Unknown basename falls back to `application/octet-stream`, matching wildcard/octet-stream filters.
    assert!(matches_mime_filter_with_database(
        &db,
        OsStr::new("exactname"),
        None,
        ["application/octet-stream"],
    ));
    assert!(matches_mime_filter_with_database(
        &db,
        OsStr::new("exactname"),
        None,
        ["*/*"],
    ));
    // Explicit detected MIME takes precedence over filename fallback and honours subclass inheritance.
    assert!(matches_mime_filter_with_database(
        &db,
        OsStr::new("exactname"),
        Some("application/x-special-text"),
        ["text/plain"],
    ));
    // Fallback directory without `magic` returns `None` from `sniff_data` without re-opening text indexes.
    assert_eq!(db.sniff_data(b"hello world"), None);
}

#[derive(Default)]
struct MimeCacheFixture<'a> {
    aliases: &'a [(&'a str, &'a str)],
    literals: &'a [(&'a str, &'a str, u32)],
    namespaces: &'a [(&'a str, &'a str, &'a str)],
    icons: &'a [(&'a str, &'a str)],
    generic_icons: &'a [(&'a str, &'a str)],
}

/// Build a valid big-endian FreeDesktop `mime.cache` v1.2 binary fixture without
/// requiring `update-mime-database` on the test host.
fn build_mime_cache_v1_2(fixture: &MimeCacheFixture<'_>) -> Vec<u8> {
    use std::collections::HashMap;

    fn pad4(buf: &mut Vec<u8>) {
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
    }

    fn write_u32(buf: &mut [u8], offset: usize, value: u32) {
        buf[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }

    fn intern(buf: &mut Vec<u8>, pool: &mut HashMap<String, u32>, text: &str) -> u32 {
        if let Some(&off) = pool.get(text) {
            return off;
        }
        let off = u32::try_from(buf.len()).expect("fixture buffer fits in u32");
        buf.extend_from_slice(text.as_bytes());
        buf.push(0);
        pad4(buf);
        pool.insert(text.to_owned(), off);
        off
    }

    // Reserve 40-byte v1.2 header.
    let mut buf = vec![0u8; 40];
    buf[0..2].copy_from_slice(&1u16.to_be_bytes());
    buf[2..4].copy_from_slice(&2u16.to_be_bytes());

    let mut pool = HashMap::new();

    let mut aliases: Vec<(u32, u32, &str)> = fixture
        .aliases
        .iter()
        .map(|&(alias, canonical)| {
            (
                intern(&mut buf, &mut pool, alias),
                intern(&mut buf, &mut pool, canonical),
                alias,
            )
        })
        .collect();
    aliases.sort_by_key(|&(_, _, key)| key);

    let mut literals: Vec<(u32, u32, u32, &str)> = fixture
        .literals
        .iter()
        .map(|&(lit, mime, wf)| {
            (
                intern(&mut buf, &mut pool, lit),
                intern(&mut buf, &mut pool, mime),
                wf,
                lit,
            )
        })
        .collect();
    literals.sort_by_key(|&(_, _, _, lit)| lit);

    let mut namespaces: Vec<(u32, u32, u32, &str, &str)> = fixture
        .namespaces
        .iter()
        .map(|&(ns, local, mime)| {
            (
                intern(&mut buf, &mut pool, ns),
                intern(&mut buf, &mut pool, local),
                intern(&mut buf, &mut pool, mime),
                ns,
                local,
            )
        })
        .collect();
    namespaces.sort_by_key(|&(_, _, _, ns, local)| (ns, local));

    let mut icons: Vec<(u32, u32, &str)> = fixture
        .icons
        .iter()
        .map(|&(mime, icon)| {
            (
                intern(&mut buf, &mut pool, mime),
                intern(&mut buf, &mut pool, icon),
                mime,
            )
        })
        .collect();
    icons.sort_by_key(|&(_, _, mime)| mime);

    let mut generic_icons: Vec<(u32, u32, &str)> = fixture
        .generic_icons
        .iter()
        .map(|&(mime, icon)| {
            (
                intern(&mut buf, &mut pool, mime),
                intern(&mut buf, &mut pool, icon),
                mime,
            )
        })
        .collect();
    generic_icons.sort_by_key(|&(_, _, mime)| mime);

    // AliasList (header offset 4)
    let alias_offset = u32::try_from(buf.len()).expect("alias offset");
    buf.extend_from_slice(
        &u32::try_from(aliases.len())
            .expect("alias count")
            .to_be_bytes(),
    );
    for (alias_off, canonical_off, _) in aliases {
        buf.extend_from_slice(&alias_off.to_be_bytes());
        buf.extend_from_slice(&canonical_off.to_be_bytes());
    }

    // ParentList (header offset 8) — empty
    let parent_offset = u32::try_from(buf.len()).expect("parent offset");
    buf.extend_from_slice(&0u32.to_be_bytes());

    // LiteralList (header offset 12)
    let literal_offset = u32::try_from(buf.len()).expect("literal offset");
    buf.extend_from_slice(
        &u32::try_from(literals.len())
            .expect("literal count")
            .to_be_bytes(),
    );
    for (lit_off, mime_off, wf, _) in literals {
        buf.extend_from_slice(&lit_off.to_be_bytes());
        buf.extend_from_slice(&mime_off.to_be_bytes());
        buf.extend_from_slice(&wf.to_be_bytes());
    }

    // ReverseSuffixTree (header offset 16) — empty
    let suffix_offset = u32::try_from(buf.len()).expect("suffix offset");
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&(suffix_offset + 8).to_be_bytes());

    // GlobList (header offset 20) — empty
    let glob_offset = u32::try_from(buf.len()).expect("glob offset");
    buf.extend_from_slice(&0u32.to_be_bytes());

    // MagicList (header offset 24) — empty
    let magic_offset = u32::try_from(buf.len()).expect("magic offset");
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&0u32.to_be_bytes());
    buf.extend_from_slice(&(magic_offset + 12).to_be_bytes());

    // NamespaceList (header offset 28)
    let namespace_offset = u32::try_from(buf.len()).expect("namespace offset");
    buf.extend_from_slice(
        &u32::try_from(namespaces.len())
            .expect("namespace count")
            .to_be_bytes(),
    );
    for (ns_off, local_off, mime_off, _, _) in namespaces {
        buf.extend_from_slice(&ns_off.to_be_bytes());
        buf.extend_from_slice(&local_off.to_be_bytes());
        buf.extend_from_slice(&mime_off.to_be_bytes());
    }

    // IconsList (header offset 32)
    let icons_offset = u32::try_from(buf.len()).expect("icons offset");
    buf.extend_from_slice(
        &u32::try_from(icons.len())
            .expect("icons count")
            .to_be_bytes(),
    );
    for (mime_off, icon_off, _) in icons {
        buf.extend_from_slice(&mime_off.to_be_bytes());
        buf.extend_from_slice(&icon_off.to_be_bytes());
    }

    // GenericIconsList (header offset 36)
    let generic_icons_offset = u32::try_from(buf.len()).expect("generic icons offset");
    buf.extend_from_slice(
        &u32::try_from(generic_icons.len())
            .expect("generic icons count")
            .to_be_bytes(),
    );
    for (mime_off, icon_off, _) in generic_icons {
        buf.extend_from_slice(&mime_off.to_be_bytes());
        buf.extend_from_slice(&icon_off.to_be_bytes());
    }

    write_u32(&mut buf, 4, alias_offset);
    write_u32(&mut buf, 8, parent_offset);
    write_u32(&mut buf, 12, literal_offset);
    write_u32(&mut buf, 16, suffix_offset);
    write_u32(&mut buf, 20, glob_offset);
    write_u32(&mut buf, 24, magic_offset);
    write_u32(&mut buf, 28, namespace_offset);
    write_u32(&mut buf, 32, icons_offset);
    write_u32(&mut buf, 36, generic_icons_offset);
    buf
}

#[test]
fn xml_namespace_refinement_and_icons_work_for_text_and_binary_mime_cache() {
    let text_root = tempfile::tempdir().expect("create text MIME dir");
    let text_mime = text_root.path().join("mime");
    fs::create_dir(&text_mime).expect("create text mime dir");
    fs::write(
        text_mime.join("XMLnamespaces"),
        "http://www.w3.org/2000/svg svg image/svg+xml\n\
         \x20xbel application/x-xbel\n\
         http://www.w3.org/1999/02/22-rdf-syntax-ns# RDF application/rdf+xml\n\
         http://example.com/ns  application/x-any-local\n",
    )
    .expect("write XMLnamespaces");
    fs::write(
        text_mime.join("icons"),
        "application/x-xbel:custom-xbel-icon\n\
         application/x-custom-doc:x-office-document\n",
    )
    .expect("write icons");
    fs::write(
        text_mime.join("aliases"),
        "application/x-xbel-alias application/x-xbel\n",
    )
    .expect("write aliases");
    fs::write(
        text_mime.join("magic"),
        b"MIME-Magic\0\n[40:application/xml]\n>0=\0\x05<?xml\n",
    )
    .expect("write xml magic");

    let text_db = MimeDatabase::from_directory(text_root.path());
    assert!(!text_db.uses_binary_cache());
    assert_eq!(
        text_db.explicit_icon("application/x-xbel").as_deref(),
        Some("custom-xbel-icon")
    );
    assert_eq!(
        text_db.explicit_icon("application/x-xbel-alias").as_deref(),
        Some("custom-xbel-icon")
    );
    assert_eq!(
        text_db
            .match_xml_namespace("http://www.w3.org/2000/svg", "svg")
            .as_deref(),
        Some("image/svg+xml")
    );
    assert_eq!(
        text_db.match_xml_namespace("", "xbel").as_deref(),
        Some("application/x-xbel")
    );
    assert_eq!(
        text_db
            .match_xml_namespace("http://example.com/ns", "anything")
            .as_deref(),
        Some("application/x-any-local")
    );

    // Explicit freedesktop category icon in `icons` contributes to category derivation.
    let custom_doc = build_from_mime(
        &text_db,
        "application/x-custom-doc",
        None,
        DetectionSource::Magic,
    );
    assert_eq!(custom_doc.category, ContentCategory::Document);

    let samples = tempfile::tempdir().expect("create sample files dir");

    // Extensionless SVG sniffed as `application/xml` refines to `image/svg+xml`.
    let svg_path = samples.path().join("logo");
    fs::write(
        &svg_path,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!-- leading comment -->\n\
         <svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><circle r=\"8\"/></svg>\n",
    )
    .expect("write svg sample");
    let svg = detect_with_database(&text_db, OsStr::new("logo"), &svg_path).expect("detect svg");
    assert_eq!(svg.mime.as_deref(), Some("image/svg+xml"));
    assert_eq!(svg.category, ContentCategory::Image);
    assert_eq!(svg.source, DetectionSource::Magic);

    // Extensionless XBEL with DOCTYPE internal subset and no xmlns refines to `application/x-xbel`.
    let xbel_path = samples.path().join("bookmarks");
    fs::write(
        &xbel_path,
        "<?xml version=\"1.0\"?>\n\
         <!DOCTYPE xbel [ <!ENTITY arrow \"a > b\"> <!-- > --> ]>\n\
         <xbel version=\"1.0\"><bookmark href=\"https://example.org\"/></xbel>\n",
    )
    .expect("write xbel sample");
    let xbel =
        detect_with_database(&text_db, OsStr::new("bookmarks"), &xbel_path).expect("detect xbel");
    assert_eq!(xbel.mime.as_deref(), Some("application/x-xbel"));
    assert_eq!(xbel.source, DetectionSource::Magic);

    // Prefixed XML root tag without XML declaration still refines via namespace binding.
    let rdf_path = samples.path().join("graph");
    fs::write(
        &rdf_path,
        "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description/></rdf:RDF>",
    )
    .expect("write rdf sample");
    let rdf = detect_with_database(&text_db, OsStr::new("graph"), &rdf_path).expect("detect rdf");
    assert_eq!(rdf.mime.as_deref(), Some("application/rdf+xml"));

    // Truncated > 8 KiB SVG file (unclosed root element within the 8 KiB read window) still refines.
    let big_svg_path = samples.path().join("huge-vector");
    let mut big_svg = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 100 100\"><path d=\"",
    );
    big_svg.push_str(&"M0 0 ".repeat(2048));
    big_svg.push_str("\"/></svg>");
    fs::write(&big_svg_path, &big_svg).expect("write truncated svg sample");
    let huge = detect_with_database(&text_db, OsStr::new("huge-vector"), &big_svg_path)
        .expect("detect huge svg");
    assert_eq!(huge.mime.as_deref(), Some("image/svg+xml"));
    assert_eq!(huge.category, ContentCategory::Image);

    // Binary `mime.cache` v1.2 fixture with `NamespaceList` (offset 28) and `IconsList` (offset 32).
    let cache_root = tempfile::tempdir().expect("create binary cache dir");
    let cache_mime = cache_root.path().join("mime");
    fs::create_dir(&cache_mime).expect("create binary cache mime dir");
    let cache_bytes = build_mime_cache_v1_2(&MimeCacheFixture {
        aliases: &[("application/x-xbel-alias", "application/x-xbel")],
        literals: &[],
        namespaces: &[
            ("", "xbel", "application/x-xbel"),
            ("http://example.com/ns", "", "application/x-any-local"),
            ("http://www.w3.org/2000/svg", "svg", "image/svg+xml"),
        ],
        icons: &[("application/x-xbel", "binary-xbel-icon")],
        generic_icons: &[],
    });
    fs::write(cache_mime.join("mime.cache"), cache_bytes).expect("write binary mime.cache");

    let cache_db = MimeDatabase::from_directory(cache_root.path());
    assert!(cache_db.uses_binary_cache());
    assert_eq!(
        cache_db.explicit_icon("application/x-xbel").as_deref(),
        Some("binary-xbel-icon")
    );
    assert_eq!(
        cache_db
            .explicit_icon("application/x-xbel-alias")
            .as_deref(),
        Some("binary-xbel-icon")
    );
    assert_eq!(
        cache_db
            .match_xml_namespace("http://www.w3.org/2000/svg", "svg")
            .as_deref(),
        Some("image/svg+xml")
    );
    assert_eq!(
        cache_db.match_xml_namespace("", "xbel").as_deref(),
        Some("application/x-xbel")
    );
    assert_eq!(
        cache_db
            .match_xml_namespace("http://example.com/ns", "other")
            .as_deref(),
        Some("application/x-any-local")
    );

    let cache_svg = detect_with_database(&cache_db, OsStr::new("huge-vector"), &big_svg_path)
        .expect("detect cache svg");
    assert_eq!(cache_svg.mime.as_deref(), Some("image/svg+xml"));
    let cache_xbel = detect_with_database(&cache_db, OsStr::new("bookmarks"), &xbel_path)
        .expect("detect cache xbel");
    assert_eq!(cache_xbel.mime.as_deref(), Some("application/x-xbel"));
}

#[test]
fn noglobs_suppresses_lower_priority_globs_without_matching_literal_sentinel() {
    let lower = tempfile::tempdir().expect("create lower XDG dir");
    let lower_mime = lower.path().join("mime");
    fs::create_dir(&lower_mime).expect("create lower mime dir");
    fs::write(
        lower_mime.join("globs2"),
        "50:text/plain:*.txt\n\
         50:text/x-plain-alias:*.alias\n\
         50:text/markdown:*.md\n",
    )
    .expect("write lower globs2");
    fs::write(
        lower_mime.join("aliases"),
        "text/x-plain-alias text/plain\n",
    )
    .expect("write lower aliases");

    // 1. Plain-text higher-priority layer with `0:text/plain:__NOGLOBS__` + replacement glob.
    let upper_text = tempfile::tempdir().expect("create upper text XDG dir");
    let upper_text_mime = upper_text.path().join("mime");
    fs::create_dir(&upper_text_mime).expect("create upper text mime dir");
    fs::write(
        upper_text_mime.join("globs2"),
        "0:text/plain:__NOGLOBS__\n\
         50:text/plain:*.custom\n",
    )
    .expect("write upper globs2");

    let text_layered = MimeDatabase::from_base_directories(&[
        upper_text.path().to_path_buf(),
        lower.path().to_path_buf(),
    ]);
    assert!(text_layered.filename_candidates("notes.txt").is_empty());
    assert!(text_layered.filename_candidates("notes.alias").is_empty());
    assert!(text_layered.filename_candidates("__NOGLOBS__").is_empty());
    assert_eq!(
        text_layered.filename_candidates("notes.custom"),
        vec!["text/plain".to_owned()]
    );
    assert_eq!(
        text_layered.filename_candidates("readme.md"),
        vec!["text/markdown".to_owned()]
    );

    // 2. Binary `mime.cache` v1.2 higher-priority layer with `__NOGLOBS__` in `LiteralList`.
    let upper_cache = tempfile::tempdir().expect("create upper cache XDG dir");
    let upper_cache_mime = upper_cache.path().join("mime");
    fs::create_dir(&upper_cache_mime).expect("create upper cache mime dir");
    let cache_bytes = build_mime_cache_v1_2(&MimeCacheFixture {
        aliases: &[],
        literals: &[
            ("CustomPlain", "text/plain", 50),
            ("__NOGLOBS__", "text/plain", 0),
        ],
        namespaces: &[],
        icons: &[],
        generic_icons: &[],
    });
    fs::write(upper_cache_mime.join("mime.cache"), cache_bytes).expect("write upper mime.cache");

    let cache_layered = MimeDatabase::from_base_directories(&[
        upper_cache.path().to_path_buf(),
        lower.path().to_path_buf(),
    ]);
    assert!(cache_layered.uses_binary_cache());
    assert!(cache_layered.filename_candidates("notes.txt").is_empty());
    assert!(cache_layered.filename_candidates("notes.alias").is_empty());
    assert!(cache_layered.filename_candidates("__NOGLOBS__").is_empty());
    assert_eq!(
        cache_layered.filename_candidates("CustomPlain"),
        vec!["text/plain".to_owned()]
    );
    assert_eq!(
        cache_layered.filename_candidates("readme.md"),
        vec!["text/markdown".to_owned()]
    );
}

#[test]
fn mime_icon_candidates_follow_explicit_icon_subclasses_generic_icon_and_media_fallback() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mime_dir = dir.path().join("mime");
    fs::create_dir_all(&mime_dir).expect("create mime dir");
    fs::write(
        mime_dir.join("icons"),
        "application/vnd.custom-doc:custom-doc-icon\n",
    )
    .expect("write icons");
    fs::write(
        mime_dir.join("subclasses"),
        "application/vnd.custom-doc text/xml\ntext/xml text/plain\n",
    )
    .expect("write subclasses");
    fs::write(mime_dir.join("generic-icons"), "text/xml:text-x-script\n")
        .expect("write generic-icons");

    let db = MimeDatabase::from_directory(dir.path());
    let candidates = super::mime_icon_candidates_with_database(&db, "application/vnd.custom-doc");
    assert_eq!(
        candidates,
        vec![
            "custom-doc-icon".to_owned(),
            "application-vnd.custom-doc".to_owned(),
            "text-xml".to_owned(),
            "text-plain".to_owned(),
            "text-x-script".to_owned(),
            "application-x-generic".to_owned(),
        ]
    );
}

#[test]
fn desktop_launchers_shortcuts_and_disk_images_receive_dedicated_categories() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mime_dir = dir.path().join("mime");
    fs::create_dir_all(&mime_dir).expect("create mime dir");
    fs::write(
        mime_dir.join("globs2"),
        concat!(
            "50:application/x-desktop:*.desktop\n",
            "50:application/x-ms-shortcut:*.lnk\n",
            "50:application/x-mswinurl:*.url\n",
            "50:application/vnd.efi.iso:*.iso\n",
            "50:application/vnd.efi.img:*.img\n",
            "50:application/x-apple-diskimage:*.dmg\n",
            "50:application/vnd.squashfs:*.squashfs\n",
            "50:application/x-qemu-disk:*.qcow2\n",
            "50:application/x-raw-floppy-disk-image:*.fd\n",
        ),
    )
    .expect("write globs2");
    fs::write(
        mime_dir.join("subclasses"),
        "application/x-desktop text/plain\napplication/x-mswinurl text/plain\n",
    )
    .expect("write subclasses");
    fs::write(
        mime_dir.join("generic-icons"),
        concat!(
            "application/x-desktop:text-x-generic\n",
            "application/x-ms-shortcut:emblem-symbolic-link\n",
            "application/x-mswinurl:emblem-symbolic-link\n",
            "application/vnd.efi.iso:media-optical\n",
            "application/x-raw-floppy-disk-image:media-floppy\n",
        ),
    )
    .expect("write generic-icons");

    let db = MimeDatabase::from_directory(dir.path());

    let desktop = classify_filename_with_database(&db, OsStr::new("zed.desktop"))
        .into_content()
        .expect("desktop content");
    assert_eq!(desktop.category, ContentCategory::Shortcut);
    assert!(
        desktop.text_previewable,
        ".desktop entries must remain text-previewable for safe inspection"
    );

    let lnk = classify_filename_with_database(&db, OsStr::new("app.lnk"))
        .into_content()
        .expect("lnk content");
    assert_eq!(lnk.category, ContentCategory::Shortcut);
    assert!(!lnk.text_previewable);

    let url = classify_filename_with_database(&db, OsStr::new("site.url"))
        .into_content()
        .expect("url content");
    assert_eq!(url.category, ContentCategory::Shortcut);
    assert!(url.text_previewable);

    for name in [
        "arch.iso",
        "rootfs.img",
        "installer.dmg",
        "live.squashfs",
        "vm.qcow2",
        "boot.fd",
    ] {
        let img = classify_filename_with_database(&db, OsStr::new(name))
            .into_content()
            .unwrap_or_else(|| panic!("{name} must classify"));
        assert_eq!(
            img.category,
            ContentCategory::DiskImage,
            "{name} must classify as DiskImage"
        );
        assert!(
            !img.text_previewable,
            "{name} must not trigger plain-text preview"
        );
    }
}

#[cfg(unix)]
#[test]
fn read_header_and_probe_content_reject_unix_fifos_without_blocking() {
    use std::os::unix::fs::symlink;

    let (_db_dir, db) = text_fixture_database();
    let root = tempfile::tempdir().expect("create fixture directory");
    let fifo = root.path().join("unopened-fifo");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::from_bits_truncate(0o600))
        .expect("create unix fifo");
    let fifo_link = root.path().join("fifo-link");
    symlink(&fifo, &fifo_link).expect("create symlink to fifo");

    assert_eq!(read_header(&fifo), None);
    assert_eq!(read_header(&fifo_link), None);
    assert_eq!(
        probe_content_with_database(&db, OsStr::new("unopened-fifo"), &fifo),
        None
    );
    assert_eq!(
        detect_with_database(&db, OsStr::new("fifo-link"), &fifo_link),
        None
    );
}

#[test]
fn reload_reclassifies_entries_and_retries_missing_xml_with_new_ancestors() {
    use crate::entities::file::directory::{Entry, MimeGeneration};

    let temp = tempfile::tempdir().expect("create MIME fixture");
    let root = temp.path().join("mime");
    fs::create_dir_all(root.join("application")).expect("create MIME directories");
    let mime = "application/x-generation-fixture";
    fs::write(root.join("globs2"), format!("50:{mime}:*.example\n")).expect("write globs");
    fs::write(root.join("subclasses"), format!("{mime} text/plain\n")).expect("write parents");
    let path = temp.path().join("record.example");
    fs::write(&path, "payload").expect("write file");
    let old = MimeGeneration::new(MimeDatabase::from_directory(temp.path()));
    let prior = Entry::inspect_in(&old, &path).expect("inspect with first dataset");
    assert!(old.descriptions().is_cached(mime));
    assert!(
        old.descriptions()
            .cached(mime)
            .expect("cached miss")
            .default_english()
            .is_none()
    );
    assert_eq!(
        prior.inspection_source().mime_ancestors[0].as_ref(),
        "text/plain"
    );

    fs::write(root.join("subclasses"), format!("{mime} image/png\n")).expect("update parents");
    fs::write(
        root.join("application/x-generation-fixture.xml"),
        "<mime-type><comment>New description</comment></mime-type>",
    )
    .expect("install formerly missing XML");
    fs::write(root.join("icons"), format!("{mime}:new-generation-icon\n")).expect("update icon");
    let next = MimeGeneration::new(MimeDatabase::from_directory(temp.path()));
    assert!(!next.descriptions().is_cached(mime));
    let updated = Entry::inspect_in(&next, &path)
        .expect("inspect with new dataset")
        .with_reused_probes(&prior);
    assert!(updated.mime_generation.same(&next));
    assert_eq!(
        next.descriptions()
            .cached(mime)
            .expect("loaded XML")
            .default_english(),
        Some("New description")
    );
    assert_eq!(
        updated.inspection_source().mime_ancestors[0].as_ref(),
        "image/png"
    );
    assert_eq!(next.mime_icon_candidates(mime)[0], "new-generation-icon");
    assert!(next.matches_mime_filter(OsStr::new("record.example"), Some(mime), ["image/png"]));
    assert_eq!(
        prior.inspection_source().mime_ancestors[0].as_ref(),
        "text/plain"
    );
    assert!(
        old.descriptions()
            .cached(mime)
            .expect("old cached miss")
            .default_english()
            .is_none()
    );
}
