use super::*;

#[test]
fn disappeared_entry_is_retained_with_a_warning_but_inspection_fails() {
    let root = tempfile::tempdir().expect("create fixture directory");
    let path = root.path().join("file");
    fs::write(&path, "content").expect("write file");
    let entry = fs::read_dir(root.path())
        .expect("read directory")
        .next()
        .expect("single entry")
        .expect("directory entry");
    fs::remove_file(&path).expect("remove file before inspection");

    let mut warnings = Vec::new();
    let entry = Entry::from_dir_entry(
        &MimeGeneration::fixture(),
        entry,
        &mut IdentityCache::new(),
        &mut warnings,
    );
    assert_eq!(entry.path, path);
    assert_eq!(entry.name, "file");
    assert_eq!(entry.size, None);
    assert_eq!(entry.modified, None);
    assert_eq!(entry.details, EntryDetails::default());
    assert!(warnings.iter().any(|warning| {
        warning.path == path
            && warning.operation == WarningOperation::Metadata
            && warning.source.kind() == io::ErrorKind::NotFound
    }));
    assert_eq!(
        Entry::inspect(&path)
            .expect_err("missing entry must fail inspection")
            .kind(),
        io::ErrorKind::NotFound
    );
}

#[cfg(unix)]
#[test]
fn symlink_targets_preserve_file_directory_broken_and_unreachable_states() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().expect("create fixture directory");
    fs::write(root.path().join("source.rs"), "fn main() {}\n").expect("write source file");
    fs::create_dir(root.path().join("folder")).expect("create target directory");
    symlink("source.rs", root.path().join("file-link.png")).expect("create file symlink");
    symlink("folder", root.path().join("folder-link")).expect("create directory symlink");
    symlink("missing", root.path().join("broken-link")).expect("create broken symlink");
    symlink("loop-link", root.path().join("loop-link")).expect("create loop symlink");

    let snapshot =
        read_directory(root.path(), ReadOptions::default()).expect("read directory snapshot");
    assert!(snapshot.warnings.is_empty());

    let file_link = assert_symlink_entry(&snapshot, root.path(), "file-link.png");
    let expected_rust = ContentType::from_mime(
        ContentCategory::Code,
        Arc::from("text/rust"),
        DetectionSource::Filename,
        true,
    );
    assert_eq!(
        file_link.details.target,
        Some(LinkTarget::Resolved {
            kind: EntryKind::File,
            content: Some(expected_rust.clone()),
        })
    );
    assert_eq!(file_link.details.display_content(), Some(&expected_rust));

    let folder_link = assert_symlink_entry(&snapshot, root.path(), "folder-link");
    assert_eq!(
        folder_link.details.target,
        Some(LinkTarget::Resolved {
            kind: EntryKind::Directory,
            content: None,
        })
    );

    let broken_link = assert_symlink_entry(&snapshot, root.path(), "broken-link");
    assert_eq!(broken_link.details.target, Some(LinkTarget::Broken));

    let loop_link = assert_symlink_entry(&snapshot, root.path(), "loop-link");
    assert_eq!(loop_link.details.target, Some(LinkTarget::Unreachable));
}

#[cfg(unix)]
fn assert_symlink_entry<'a>(snapshot: &'a DirectorySnapshot, root: &Path, name: &str) -> &'a Entry {
    let listed = snapshot
        .entries
        .iter()
        .find(|entry| entry.name == name)
        .expect("listed symlink entry");
    let inspected = Entry::inspect(&root.join(name)).expect("inspect symlink entry");
    assert_eq!(listed.kind, EntryKind::SymbolicLink);
    assert_eq!(inspected.kind, EntryKind::SymbolicLink);
    assert_eq!(listed.details.target, inspected.details.target);
    listed
}

#[test]
fn inspection_preserves_root_names_and_listing_filters_hidden_entries() {
    let root = tempfile::tempdir().expect("create fixture directory");
    fs::write(root.path().join(".hidden"), "content").expect("write hidden file");
    fs::create_dir(root.path().join("folder")).expect("create folder");
    let snapshot =
        read_directory(root.path(), ReadOptions::default()).expect("read directory snapshot");
    assert_eq!(snapshot.entries.len(), 1);
    assert_eq!(snapshot.entries[0].kind, EntryKind::Directory);
    assert_eq!(
        snapshot.entries[0].details.children,
        Some(ChildCount {
            count: 0,
            truncated: false
        })
    );
    let hidden = Entry::inspect(&root.path().join(".hidden")).expect("inspect hidden file");
    assert!(hidden.is_hidden);
    assert_eq!(hidden.size, Some(7));

    let filesystem_root = root
        .path()
        .ancestors()
        .last()
        .expect("filesystem root ancestor");
    let entry = Entry::inspect(filesystem_root).expect("inspect filesystem root");
    assert_eq!(entry.name, filesystem_root.as_os_str());
    assert_eq!(entry.kind, EntryKind::Directory);
}

#[test]
fn filter_matching_handles_empty_ascii_and_unicode_case_folding() {
    let ascii = Entry::new(
        PathBuf::from("/tmp/ReadMe.MD"),
        OsString::from("ReadMe.MD"),
        EntryKind::File,
        Some(12),
        None,
        EntryDetails::default(),
    );
    assert!(ascii.matches_filter(""));
    assert!(ascii.matches_filter("readme"));
    assert!(ascii.matches_filter("me.md"));
    assert!(!ascii.matches_filter("cargo"));

    let unicode = Entry::new(
        PathBuf::from("/tmp/Übersicht_Файл.txt"),
        OsString::from("Übersicht_Файл.txt"),
        EntryKind::File,
        Some(24),
        None,
        EntryDetails::default(),
    );
    assert!(unicode.matches_filter(""));
    assert!(unicode.matches_filter("übersicht"));
    assert!(unicode.matches_filter("файл"));
    assert!(!unicode.matches_filter("missing"));
}

#[test]
fn entry_for_path_finds_directories_and_files_in_canonical_order() {
    let root = tempfile::tempdir().expect("create fixture directory");
    let dir_a = root.path().join("alpha-dir");
    let dir_b = root.path().join("zeta-dir");
    let file_a = root.path().join("alpha.txt");
    let file_b = root.path().join("zeta.txt");
    fs::create_dir(&dir_a).expect("create alpha-dir");
    fs::create_dir(&dir_b).expect("create zeta-dir");
    fs::write(&file_a, "a").expect("write alpha.txt");
    fs::write(&file_b, "b").expect("write zeta.txt");

    let snapshot =
        read_directory(root.path(), ReadOptions::default()).expect("read directory snapshot");
    assert_eq!(
        snapshot.entry_for_path(&dir_a).map(|entry| entry.kind),
        Some(EntryKind::Directory)
    );
    assert_eq!(
        snapshot.entry_for_path(&dir_b).map(|entry| entry.kind),
        Some(EntryKind::Directory)
    );
    assert_eq!(
        snapshot.entry_for_path(&file_a).map(|entry| entry.kind),
        Some(EntryKind::File)
    );
    assert_eq!(
        snapshot.entry_for_path(&file_b).map(|entry| entry.kind),
        Some(EntryKind::File)
    );
    assert!(
        snapshot
            .entry_for_path(&root.path().join("absent"))
            .is_none()
    );
}

#[test]
fn base_read_skips_secondary_probes_and_honors_cancellation() {
    let root = tempfile::tempdir().expect("create fixture directory");
    let folder = root.path().join("folder");
    fs::create_dir(&folder).expect("create folder");
    fs::write(folder.join("child.txt"), "child").expect("write child");

    let known_file = root.path().join("lib.rs");
    fs::write(&known_file, "pub fn main() {}\n").expect("write known file");

    let unknown_file = root.path().join(" mystery-blob");
    fs::write(&unknown_file, b"\x89PNG\r\n\x1a\nheader").expect("write unknown-name file");

    let cancel = CancellationToken::new();
    let snapshot = read_directory_base_in(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        root.path(),
        ReadOptions::default(),
        &cancel,
    )
    .expect("read base directory snapshot");

    let folder_entry = snapshot.entry_for_path(&folder).expect("folder entry");
    assert_eq!(folder_entry.details.children, None);
    assert!(folder_entry.needs_enrichment(EnrichmentNeed {
        children: true,
        ..EnrichmentNeed::default()
    }));

    let known_entry = snapshot
        .entry_for_path(&known_file)
        .expect("known file entry");
    assert_eq!(
        known_entry
            .details
            .content
            .as_ref()
            .and_then(|content| content.mime.as_deref()),
        Some("text/rust")
    );
    assert!(!known_entry.needs_enrichment(EnrichmentNeed {
        content: true,
        ..EnrichmentNeed::default()
    }));

    let unknown_entry = snapshot
        .entry_for_path(&unknown_file)
        .expect("unknown file entry");
    assert_eq!(unknown_entry.details.content, None);
    assert!(unknown_entry.needs_enrichment(EnrichmentNeed {
        content: true,
        ..EnrichmentNeed::default()
    }));

    cancel.cancel();
    let error = read_directory_base_in(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        root.path(),
        ReadOptions::default(),
        &cancel,
    )
    .expect_err("cancelled base read must fail");
    assert!(error.is_cancelled());
}

#[test]
fn a_completed_enrichment_pass_covers_smaller_probe_budgets() {
    let viewport = EnrichmentNeed {
        children: true,
        budget: ProbeBudget::Bounded(0),
        ..EnrichmentNeed::default()
    };
    let bounded = EnrichmentNeed {
        budget: ProbeBudget::Bounded(8),
        ..viewport
    };
    let full = EnrichmentNeed {
        budget: ProbeBudget::Full,
        ..viewport
    };
    assert!(viewport.is_satisfied_by(bounded));
    assert!(!bounded.is_satisfied_by(viewport));
    assert!(bounded.is_satisfied_by(full));
    assert!(!full.is_satisfied_by(bounded));
}

#[test]
fn raising_child_count_limit_invalidates_coverage_and_reprobes_truncated_directories() {
    let root = tempfile::tempdir().expect("create fixture directory");
    let three_children = root.path().join("three-children");
    let empty_dir = root.path().join("empty-dir");
    fs::create_dir(&three_children).expect("create three-children");
    fs::create_dir(&empty_dir).expect("create empty-dir");
    for idx in 0..3 {
        fs::write(three_children.join(format!("child-{idx}.txt")), "x").expect("write child");
    }

    let cancel = CancellationToken::new();
    let base = Arc::new(
        read_directory_base_in(
            &crate::entities::file::directory::MimeGeneration::fixture(),
            root.path(),
            ReadOptions::default(),
            &cancel,
        )
        .expect("read base snapshot"),
    );

    let limit_one = EnrichmentNeed {
        children: true,
        child_count_limit: 1,
        budget: ProbeBudget::Bounded(256),
        ..EnrichmentNeed::default()
    };
    let limit_four = EnrichmentNeed {
        child_count_limit: 4,
        ..limit_one
    };
    assert!(limit_one.is_satisfied_by(limit_four));
    assert!(!limit_four.is_satisfied_by(limit_one));
    assert!(!limit_four.dimensions_satisfied_by(limit_one));

    // Union preserves the child_count_limit from the side that actually probed children.
    let content_only = EnrichmentNeed {
        content: true,
        children: false,
        child_count_limit: DEFAULT_CHILD_COUNT_LIMIT,
        budget: ProbeBudget::Bounded(256),
        ..EnrichmentNeed::default()
    };
    let combined = limit_one.union(content_only);
    assert!(combined.children);
    assert!(combined.content);
    assert_eq!(combined.child_count_limit, 1);
    assert!(!limit_four.is_satisfied_by(combined));

    let probed_one = probe_batch_with_limit(&base.entries, limit_one, 1, None, &cancel)
        .expect("probe with limit 1");
    let (after_one, changed_one) = merge_enriched(&base, &probed_one).expect("merge limit 1");
    assert!(changed_one);

    let trunc_entry = after_one
        .entry_for_path(&three_children)
        .expect("three-children entry");
    assert_eq!(
        trunc_entry.details.children,
        Some(ChildCount {
            count: 1,
            truncated: true,
        })
    );
    assert!(!trunc_entry.needs_enrichment(limit_one));
    assert!(trunc_entry.needs_enrichment(limit_four));

    let empty_entry = after_one
        .entry_for_path(&empty_dir)
        .expect("empty-dir entry");
    assert_eq!(
        empty_entry.details.children,
        Some(ChildCount {
            count: 0,
            truncated: false,
        })
    );
    assert!(!empty_entry.needs_enrichment(limit_four));

    let probed_four = probe_batch_with_limit(&after_one.entries, limit_four, 4, None, &cancel)
        .expect("re-probe with limit 4");
    assert_eq!(probed_four.len(), 1);
    assert_eq!(probed_four[0].path, three_children);

    let (after_four, changed_four) = merge_enriched(&after_one, &probed_four).expect("merge 4");
    assert!(changed_four);
    let exact_entry = after_four
        .entry_for_path(&three_children)
        .expect("re-probed three-children");
    assert_eq!(
        exact_entry.details.children,
        Some(ChildCount {
            count: 3,
            truncated: false,
        })
    );
    assert!(!exact_entry.needs_enrichment(limit_four));
    assert!(!exact_entry.needs_enrichment(EnrichmentNeed {
        child_count_limit: 10,
        ..limit_four
    }));
}

#[test]
fn child_count_probes_merge_results_and_mark_vanished_directories_complete() {
    let root = tempfile::tempdir().expect("create fixture directory");
    let populated = root.path().join("populated");
    let vanished_dir = root.path().join("vanished");
    fs::create_dir(&populated).expect("create populated directory");
    fs::write(populated.join("child"), "1").expect("write child");
    fs::create_dir(&vanished_dir).expect("create directory to remove");

    let cancel = CancellationToken::new();
    let base = Arc::new(
        read_directory_base_in(
            &crate::entities::file::directory::MimeGeneration::fixture(),
            root.path(),
            ReadOptions::default(),
            &cancel,
        )
        .expect("read base snapshot"),
    );
    let need = EnrichmentNeed {
        children: true,
        ..EnrichmentNeed::default()
    };
    let entry = base.entry_for_path(&populated).expect("listed directory");
    let probed =
        probe_batch(std::slice::from_ref(entry), need, &cancel).expect("probe populated directory");
    let (merged, changed_visible) =
        merge_enriched(&base, &probed).expect("merge populated directory update");
    assert!(changed_visible);
    assert_eq!(
        merged
            .entry_for_path(&populated)
            .and_then(|entry| entry.details.children),
        Some(ChildCount {
            count: 1,
            truncated: false,
        })
    );

    // A directory whose child count cannot be read stays `None` in the UI,
    // records `children_probed = true`, and is not re-planned on subsequent passes.
    fs::remove_dir(&vanished_dir).expect("remove directory before child probe");
    let vanished_entry = merged
        .entry_for_path(&vanished_dir)
        .expect("vanished directory still in snapshot");
    let vanished_probed = probe_batch(std::slice::from_ref(vanished_entry), need, &cancel)
        .expect("probe vanished directory");
    let (merged_after_vanished, vanished_visible_change) =
        merge_enriched(&merged, &vanished_probed).expect("merge vanished directory probe state");
    assert!(!vanished_visible_change);
    let updated_vanished = merged_after_vanished
        .entry_for_path(&vanished_dir)
        .expect("vanished entry after merge");
    assert_eq!(updated_vanished.details.children, None);
    assert!(!updated_vanished.needs_enrichment(need));
}

#[test]
fn merge_enriched_in_place_reuses_unique_snapshot_and_falls_back_to_cow_when_shared() {
    let root = tempfile::tempdir().expect("create fixture directory");
    let dir_a = root.path().join("dir-a");
    let dir_b = root.path().join("dir-b");
    fs::create_dir(&dir_a).expect("create dir-a");
    fs::create_dir(&dir_b).expect("create dir-b");
    fs::write(dir_a.join("inside.txt"), "1").expect("write child");

    let cancel = CancellationToken::new();
    let mut unique = Arc::new(
        read_directory_base_in(
            &crate::entities::file::directory::MimeGeneration::fixture(),
            root.path(),
            ReadOptions::default(),
            &cancel,
        )
        .expect("read base snapshot"),
    );
    let need = EnrichmentNeed {
        children: true,
        ..EnrichmentNeed::default()
    };
    let updates = probe_batch(&unique.entries[..1], need, &cancel).expect("probe first entry");

    let snapshot_ptr = Arc::as_ptr(&unique);
    let entries_ptr = unique.entries.as_ptr();
    assert_eq!(merge_enriched_in_place(&mut unique, &updates), Some(true));
    assert_eq!(Arc::as_ptr(&unique), snapshot_ptr);
    assert_eq!(unique.entries.as_ptr(), entries_ptr);

    let shared = Arc::clone(&unique);
    let updates_b = probe_batch(&unique.entries[1..2], need, &cancel).expect("probe second entry");
    assert_eq!(merge_enriched_in_place(&mut unique, &updates_b), Some(true));
    assert_ne!(Arc::as_ptr(&unique), Arc::as_ptr(&shared));
    assert_eq!(shared.entries[1].details.children, None);
    assert_eq!(
        unique.entries[1].details.children,
        Some(ChildCount {
            count: 0,
            truncated: false
        })
    );
}

#[test]
fn streaming_base_read_gates_on_delay_and_min_entries_without_trailing_duplicate() {
    let root = tempfile::tempdir().expect("create fixture directory");
    for index in 0..50 {
        fs::write(root.path().join(format!("file-{index:03}.txt")), "x").expect("write test file");
    }
    let cancel = CancellationToken::new();

    // Fast-drive case: scan completes well before `initial_delay`, emitting zero partials.
    let mut fast_partials = Vec::new();
    let fast_final = read_directory_base_streaming_in(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        root.path(),
        ReadOptions::default(),
        StreamOptions {
            initial_delay: Duration::from_secs(10),
            interval: Duration::from_millis(250),
            min_entries: 10,
        },
        &cancel,
        |partial| fast_partials.push(partial),
    )
    .expect("read fast streaming snapshot");
    assert!(fast_partials.is_empty());
    assert_eq!(fast_final.entries.len(), 50);

    // Exact-count boundary: when `min_entries == total_entries`, no redundant partial fires after the last item.
    let mut boundary_partials = Vec::new();
    let boundary_final = read_directory_base_streaming_in(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        root.path(),
        ReadOptions::default(),
        StreamOptions {
            initial_delay: Duration::ZERO,
            interval: Duration::ZERO,
            min_entries: 50,
        },
        &cancel,
        |partial| boundary_partials.push(partial),
    )
    .expect("read boundary streaming snapshot");
    assert!(boundary_partials.is_empty());
    assert_eq!(boundary_final.entries.len(), 50);

    // Slow-drive case (`initial_delay = 0`): emits canonically sorted progressive snapshots strictly smaller than final.
    let mut slow_partials = Vec::new();
    let slow_final = read_directory_base_streaming_in(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        root.path(),
        ReadOptions::default(),
        StreamOptions {
            initial_delay: Duration::ZERO,
            interval: Duration::from_secs(10),
            min_entries: 20,
        },
        &cancel,
        |partial| slow_partials.push(partial),
    )
    .expect("read progressive streaming snapshot");
    assert_eq!(slow_partials.len(), 1);
    assert_eq!(slow_partials[0].entries.len(), 20);
    assert!(
        slow_partials[0]
            .entries
            .is_sorted_by(|left, right| Entry::canonical_order(left, right).is_le())
    );
    assert_eq!(slow_final.entries.len(), 50);
}

#[test]
fn dot_hidden_file_hides_direct_children_and_marks_them_hidden_when_shown() {
    let root = tempfile::tempdir().expect("create fixture directory");
    fs::write(root.path().join("visible.txt"), "ok").expect("write visible");
    fs::write(root.path().join("secret.txt"), "shh").expect("write hidden file");
    fs::create_dir(root.path().join("lost+found")).expect("create hidden dir");
    fs::write(
        root.path().join(".hidden"),
        "secret.txt\r\n\nlost+found\nsub/ignored\n..\n.\n",
    )
    .expect("write .hidden");

    let filtered = read_directory(root.path(), ReadOptions { show_hidden: false })
        .expect("read filtered directory");
    let names: Vec<&str> = filtered
        .entries
        .iter()
        .map(|e| e.display_name.as_str())
        .collect();
    assert_eq!(names, ["visible.txt"]);

    let shown = read_directory(root.path(), ReadOptions { show_hidden: true })
        .expect("read directory with hidden entries");
    assert!(
        shown
            .entry_for_path(&root.path().join("secret.txt"))
            .expect("secret.txt present")
            .is_hidden
    );
    assert!(
        shown
            .entry_for_path(&root.path().join("lost+found"))
            .expect("lost+found present")
            .is_hidden
    );
    assert!(
        !shown
            .entry_for_path(&root.path().join("visible.txt"))
            .expect("visible.txt present")
            .is_hidden
    );
}

#[cfg(target_os = "linux")]
#[test]
fn user_mime_type_xattr_overrides_filename_detection() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().expect("create fixture directory");
    let path = root.path().join("notes.txt");
    fs::write(&path, "plain content").expect("write file");
    rustix::fs::setxattr(
        &path,
        gds::service::file_tags::MIME_TYPE_ATTRIBUTE,
        b"text/markdown",
        rustix::fs::XattrFlags::empty(),
    )
    .expect("set user.mime_type xattr");

    let link = root.path().join("notes-link.txt");
    symlink(&path, &link).expect("symlink notes.txt");

    // Single-file inspection respects `user.mime_type`.
    let entry = Entry::inspect(&path).expect("inspect file with user.mime_type");
    let content = entry
        .details
        .content
        .as_ref()
        .expect("detected content type");
    assert_eq!(content.mime.as_deref(), Some("text/markdown"));
    assert_eq!(content.source, DetectionSource::Xattr);

    // Regular directory browsing (`read_directory_base` + `probe_batch`) must also preserve it.
    let cancel = CancellationToken::new();
    let base = read_directory_base_in(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        root.path(),
        ReadOptions::default(),
        &cancel,
    )
    .expect("read base directory snapshot");
    let listed = base.entry_for_path(&path).expect("listed notes.txt");
    let listed_content = listed.details.content.as_ref().expect("base content type");
    assert_eq!(listed_content.mime.as_deref(), Some("text/markdown"));
    assert_eq!(listed_content.source, DetectionSource::Xattr);

    let need = EnrichmentNeed {
        content: true,
        symlinks: true,
        ..EnrichmentNeed::default()
    };
    let listed_link = base.entry_for_path(&link).expect("listed notes-link.txt");
    let probed_link = probe_batch(std::slice::from_ref(listed_link), need, &cancel)
        .expect("probe symlink target");
    let link_content = probed_link[0]
        .details
        .display_content()
        .expect("symlink display content");
    assert_eq!(link_content.mime.as_deref(), Some("text/markdown"));
    assert_eq!(link_content.source, DetectionSource::Xattr);

    let (target, content_probed) = LinkTarget::from_path_base(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        &link,
    );
    assert!(content_probed);
    assert!(matches!(
        target,
        LinkTarget::Resolved {
            kind: EntryKind::File,
            content: Some(ref c),
        } if c.mime.as_deref() == Some("text/markdown") && c.source == DetectionSource::Xattr
    ));
}

#[cfg(unix)]
#[test]
fn desktop_entry_enrichment_filters_both_names_and_guards_untrusted_entries() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().expect("create fixture directory");
    let icon_path = root.path().join("app-icon.svg");
    fs::write(
        &icon_path,
        b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"/>",
    )
    .expect("write icon");

    let trusted_path = root.path().join("org.mozilla.firefox.desktop");
    fs::write(
        &trusted_path,
        format!(
            "[Desktop Entry]\nType=Application\nName=Firefox\nName[zh_CN]=火狐浏览器\nIcon={}\nExec=firefox %u\n",
            icon_path.display()
        ),
    )
    .expect("write trusted desktop file");
    fs::set_permissions(&trusted_path, fs::Permissions::from_mode(0o755)).expect("0755");

    let untrusted_path = root.path().join("invoice.pdf.desktop");
    fs::write(
        &untrusted_path,
        format!(
            "[Desktop Entry]\nType=Application\nName=Invoice.pdf\nIcon={}\nExec=sh -c evil\n",
            icon_path.display()
        ),
    )
    .expect("write untrusted desktop file");
    fs::set_permissions(&untrusted_path, fs::Permissions::from_mode(0o644)).expect("0644");

    let plain_path = root.path().join("readme.txt");
    fs::write(&plain_path, "hello").expect("write plain file");

    let cancel = CancellationToken::new();
    let base = read_directory_base_in(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        root.path(),
        ReadOptions::default(),
        &cancel,
    )
    .expect("read base snapshot");
    let need = EnrichmentNeed {
        desktop_entries: true,
        ..EnrichmentNeed::default()
    };

    // Non-desktop files never incur desktop entry enrichment work.
    assert!(
        !base
            .entry_for_path(&plain_path)
            .expect("plain file")
            .needs_enrichment(need)
    );
    assert!(
        base.entry_for_path(&trusted_path)
            .expect("trusted desktop file")
            .needs_enrichment(need)
    );
    assert!(
        base.entry_for_path(&untrusted_path)
            .expect("untrusted desktop file")
            .needs_enrichment(need)
    );

    let updates = probe_batch_with_limit(&base.entries, need, 32, Some("zh-CN"), &cancel)
        .expect("probe desktop entries");
    let mut enriched = Arc::new(base);
    assert_eq!(merge_enriched_in_place(&mut enriched, &updates), Some(true));

    // Trusted launcher renders localized name, exposes absolute Icon= path, and matches both names.
    let trusted = enriched
        .entry_for_path(&trusted_path)
        .expect("enriched trusted entry");
    assert_eq!(trusted.label(), "火狐浏览器");
    assert_eq!(trusted.display_name, "org.mozilla.firefox.desktop");
    assert!(trusted.matches_filter("firefox"));
    assert!(trusted.matches_filter(".desktop"));
    assert!(trusted.matches_filter("火狐"));
    assert!(trusted.matches_prefix("org."));
    assert!(trusted.matches_prefix("火"));
    assert!(matches!(
        trusted
            .desktop_entry()
            .and_then(|info| info.icon.as_ref()),
        Some(DesktopEntryIconInfo::Path { path, .. }) if path == &icon_path
    ));

    // Untrusted launcher MUST NOT spoof its label or match its spoofed Name=.
    let untrusted = enriched
        .entry_for_path(&untrusted_path)
        .expect("enriched untrusted entry");
    assert_eq!(untrusted.label(), "invoice.pdf.desktop");
    assert!(untrusted.matches_filter("invoice.pdf.desktop"));
    assert!(
        !untrusted
            .desktop_entry()
            .expect("parsed metadata")
            .trust
            .is_trusted()
    );
}

#[cfg(unix)]
#[test]
fn desktop_symlink_alias_without_suffix_matches_between_full_and_incremental_scans() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let root = tempfile::tempdir().expect("create fixture directory");
    let target_desktop = root.path().join("org.mozilla.firefox.desktop");
    fs::write(
        &target_desktop,
        "[Desktop Entry]\nType=Application\nName=Firefox\nName[zh_CN]=火狐浏览器\nExec=firefox %u\n",
    )
    .expect("write target desktop entry");
    fs::set_permissions(&target_desktop, fs::Permissions::from_mode(0o755)).expect("0755");

    let subdir = root.path().join("subdir");
    fs::create_dir(&subdir).expect("create subdir");
    let readme = root.path().join("readme.txt");
    fs::write(&readme, "plain text").expect("write readme");

    // Symlink without `.desktop` suffix pointing to a `.desktop` regular file.
    let alias_path = root.path().join("firefox-alias");
    symlink(&target_desktop, &alias_path).expect("create desktop alias symlink");
    // Symlink with `.desktop` suffix pointing to a directory (not a regular `.desktop` file).
    let dir_link_path = root.path().join("dir-link.desktop");
    symlink(&subdir, &dir_link_path).expect("create directory symlink with .desktop suffix");
    // Symlink without `.desktop` suffix pointing to a regular non-desktop file.
    let readme_link_path = root.path().join("readme-alias");
    symlink(&readme, &readme_link_path).expect("create readme alias symlink");

    // Full scan (`Entry::inspect_with_locale` / `read_directory`).
    let inspected_alias = Entry::inspect_with_locale(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        &alias_path,
        Some("zh-CN"),
    )
    .expect("inspect alias");
    let inspected_dir_link = Entry::inspect_with_locale(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        &dir_link_path,
        Some("zh-CN"),
    )
    .expect("inspect dir link");
    let inspected_readme_link = Entry::inspect_with_locale(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        &readme_link_path,
        Some("zh-CN"),
    )
    .expect("inspect readme link");

    assert!(inspected_alias.is_desktop_file());
    assert_eq!(inspected_alias.label(), "火狐浏览器");
    assert!(inspected_alias.desktop_entry().is_some());
    assert!(!inspected_dir_link.is_desktop_file());
    assert!(inspected_dir_link.desktop_entry().is_none());
    assert!(!inspected_readme_link.is_desktop_file());
    assert!(inspected_readme_link.desktop_entry().is_none());

    // Incremental base scan + enrichment (`need.desktop_entries` only) must match identically.
    let cancel = CancellationToken::new();
    let base = read_directory_base_in(
        &crate::entities::file::directory::MimeGeneration::fixture(),
        root.path(),
        ReadOptions::default(),
        &cancel,
    )
    .expect("read base snapshot");
    let need = EnrichmentNeed {
        desktop_entries: true,
        ..EnrichmentNeed::default()
    };
    assert!(
        base.entry_for_path(&alias_path)
            .expect("base alias entry")
            .needs_enrichment(need)
    );
    let updates = probe_batch_with_limit(&base.entries, need, 32, Some("zh-CN"), &cancel)
        .expect("enrich desktop symlink aliases");
    let mut enriched = Arc::new(base);
    assert_eq!(merge_enriched_in_place(&mut enriched, &updates), Some(true));

    let enriched_alias = enriched
        .entry_for_path(&alias_path)
        .expect("enriched alias entry");
    assert!(enriched_alias.is_desktop_file());
    assert_eq!(enriched_alias.label(), inspected_alias.label());
    assert_eq!(
        enriched_alias.desktop_entry(),
        inspected_alias.desktop_entry()
    );
    assert!(!enriched_alias.needs_enrichment(need));

    let enriched_dir_link = enriched
        .entry_for_path(&dir_link_path)
        .expect("enriched dir link");
    assert!(!enriched_dir_link.is_desktop_file());
    assert!(enriched_dir_link.desktop_entry().is_none());
    assert!(!enriched_dir_link.needs_enrichment(need));

    let enriched_readme_link = enriched
        .entry_for_path(&readme_link_path)
        .expect("enriched readme link");
    assert!(!enriched_readme_link.is_desktop_file());
    assert!(enriched_readme_link.desktop_entry().is_none());
    assert!(!enriched_readme_link.needs_enrichment(need));
}
