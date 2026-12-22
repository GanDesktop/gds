use std::{fs, path::PathBuf};

use gds::service::archive::{
    ArchiveAddress, ArchivePath, CompressionLevel, ConflictPolicy, CreateOptions, Progress,
    WriteFormat, create_archive,
};
use tokio_util::sync::CancellationToken;
use zgui::prelude::{AnyView, GetUntracked as _};

use super::{ArchiveOps, format_archive_progress, group_archive_uris};
use crate::{
    entities::location::{Location, volumes::Snapshot},
    features::file_operations::{
        archive::{ExtractDestination, ExtractRequest, ExtractScope},
        paste::{ConflictAction, ConflictKind, ConflictResolution},
    },
    pages::workspace::{
        navigation::Navigator,
        operations::{
            Dispatch, LocalOps,
            local::{CopyTarget, resolve_copy_target},
        },
        shell::{chrome::tests::run_browser_harness, view::tests::wait_for_ui},
        state::model::{Contents, Prompt, Row, archive_task_key},
    },
};

fn build_archive(sources: &[PathBuf], destination: &std::path::Path, options: CreateOptions) {
    let cancel = CancellationToken::new();
    create_archive(sources, destination, &options, &cancel, None).expect("create test archive");
}

#[test]
fn group_archive_uris_preserves_parent_strip_prefix_and_deduplicates() {
    let a = ArchiveAddress::new(
        "/tmp/a.zip",
        ArchivePath::parse("nested/dir/one.txt").expect("inner one"),
    );
    let a_dup = a.clone();
    let b = ArchiveAddress::new(
        "/tmp/a.zip",
        ArchivePath::parse("nested/dir/two.txt").expect("inner two"),
    );
    let c = ArchiveAddress::new("/tmp/a.zip", ArchivePath::parse("top.txt").expect("top"));
    let dest = PathBuf::from("/tmp/out");

    let batches = group_archive_uris(vec![a, a_dup, b, c], &dest);
    assert_eq!(batches.len(), 2);
    assert_eq!(
        batches[0].scope,
        ExtractScope::Selected {
            entries: vec![
                ArchivePath::parse("nested/dir/one.txt").expect("one"),
                ArchivePath::parse("nested/dir/two.txt").expect("two"),
            ],
            strip_prefix: Some(ArchivePath::parse("nested/dir").expect("prefix")),
        }
    );
    assert_eq!(
        batches[1].scope,
        ExtractScope::Selected {
            entries: vec![ArchivePath::parse("top.txt").expect("top")],
            strip_prefix: None,
        }
    );
}

#[test]
fn format_archive_progress_includes_clamped_percentage_only_when_total_known() {
    assert_eq!(format_archive_progress(&Progress::default()), None);

    let known = Progress {
        entries_done: 1,
        entries_total: 4,
        bytes_done: 210 * 1024 * 1024,
        bytes_total: Some(500 * 1024 * 1024),
        current_item: Some("video.mkv".to_owned()),
    };
    assert_eq!(
        format_archive_progress(&known).as_deref(),
        Some("1/4 · 42% · 210.0 MiB / 500.0 MiB · video.mkv")
    );

    let clamped = Progress {
        bytes_done: 600,
        bytes_total: Some(500),
        ..Progress::default()
    };
    assert_eq!(
        format_archive_progress(&clamped).as_deref(),
        Some("100% · 600 B / 500 B")
    );

    let unknown = Progress {
        bytes_done: 2048,
        bytes_total: None,
        current_item: Some("stream.tar".to_owned()),
        ..Progress::default()
    };
    assert_eq!(
        format_archive_progress(&unknown).as_deref(),
        Some("2.0 KiB · stream.tar")
    );

    let zero_total = Progress {
        bytes_done: 2048,
        bytes_total: Some(0),
        ..Progress::default()
    };
    assert_eq!(
        format_archive_progress(&zero_total).as_deref(),
        Some("2.0 KiB")
    );
}

#[test]
fn extract_here_handles_single_root_and_multi_root_archives() {
    let temp = tempfile::tempdir().expect("tempdir");
    let workspace = temp.path().join("ws");
    let single_src = temp.path().join("single-src");
    let multi_src = temp.path().join("multi-src");
    fs::create_dir_all(&workspace).expect("create ws");
    fs::create_dir_all(single_src.join("bundle")).expect("create bundle");
    fs::write(single_src.join("bundle/hello.txt"), b"single root").expect("write hello");

    let single_zip = workspace.join("single.zip");
    build_archive(
        &[single_src.join("bundle")],
        &single_zip,
        CreateOptions::default(),
    );

    fs::create_dir_all(&multi_src).expect("create multi");
    fs::write(multi_src.join("one.txt"), b"1").expect("write one");
    fs::write(multi_src.join("two.txt"), b"2").expect("write two");
    let multi_zip = workspace.join("multi.zip");
    build_archive(
        &[multi_src.join("one.txt"), multi_src.join("two.txt")],
        &multi_zip,
        CreateOptions::default(),
    );

    let ws_for_test = workspace.clone();
    run_browser_harness(
        &workspace,
        (1100.0, 700.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        move |harness, browser| {
            let ctx = browser.context();
            wait_for_ui(harness, "initial ws loaded", |_| {
                ctx.read_untracked(|s| !s.tab().navigation.is_loading())
            });

            let tab_id = ctx.read_untracked(|s| s.tab().id);
            let task_key = archive_task_key(tab_id);

            // Single top-level folder extracts directly into workspace without wrapping.
            ArchiveOps(ctx).extract_here(single_zip);
            wait_for_ui(harness, "single-root extracted", |_| {
                ws_for_test.join("bundle/hello.txt").exists()
                    && !ctx.is_background_task_busy_untracked(&task_key)
            });
            assert_eq!(
                fs::read_to_string(ws_for_test.join("bundle/hello.txt")).expect("read hello"),
                "single root"
            );

            // Multi-entry archive extracts into a smart `multi/` subfolder.
            ArchiveOps(ctx).extract_here(multi_zip);
            wait_for_ui(harness, "multi-root extracted", |_| {
                ws_for_test.join("multi/one.txt").exists()
                    && ws_for_test.join("multi/two.txt").exists()
                    && !ctx.is_background_task_busy_untracked(&task_key)
            });
        },
    );
}

#[test]
fn copy_in_archive_and_paste_in_local_dir_extracts_selected_entry_with_strip_prefix() {
    let temp = tempfile::tempdir().expect("tempdir");
    let src = temp.path().join("src");
    let dest = temp.path().join("dest");
    fs::create_dir_all(src.join("a/b")).expect("create a/b");
    fs::create_dir_all(&dest).expect("create dest");
    fs::write(src.join("a/b/picked.txt"), b"copied from archive").expect("write picked");
    fs::write(src.join("a/b/other.txt"), b"not copied").expect("write other");

    let archive_path = temp.path().join("data.zip");
    build_archive(&[src.join("a")], &archive_path, CreateOptions::default());

    let nested_addr = ArchiveAddress::new(&archive_path, ArchivePath::parse("a/b").expect("a/b"));
    let dest_for_test = dest.clone();
    run_browser_harness(
        &dest,
        (1100.0, 700.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        move |harness, browser| {
            let ctx = browser.context();
            let nav = Navigator(ctx);
            nav.open(Location::Archive(nested_addr.clone()));
            wait_for_ui(harness, "archive subfolder loaded", |_| {
                ctx.read_untracked(|s| {
                    matches!(s.tab().contents, Contents::Archive { .. })
                        && !s.tab().navigation.is_loading()
                        && s.tab().rows.iter().any(|r| r.label() == "picked.txt")
                })
            });

            // Select only `picked.txt`.
            ctx.update(|state| {
                let tab = state.tab_mut();
                let key = tab
                    .rows
                    .iter()
                    .find(|row| matches!(row, Row::Archive(item) if item.meta.name == "picked.txt"))
                    .expect("picked.txt row")
                    .key();
                tab.navigation.view_mut().selection.set_single(key);
            });
            assert!(matches!(
                ctx.read_untracked(|s| resolve_copy_target(s.tab())),
                CopyTarget::Archive(ref uris) if uris.len() == 1
            ));

            // Cut in read-only archive must be a no-op.
            LocalOps(ctx).copy(true);
            harness.settle(4);
            assert!(ctx.services().clipboard.uri_snapshot_untracked().is_none());

            // Copy writes `archive://` URI to clipboard.
            LocalOps(ctx).copy(false);
            for _ in 0..32 {
                harness.pump();
                let _ = zgui::reactive::flush();
                if ctx.services().clipboard.uri_snapshot_untracked().is_some() {
                    break;
                }
            }
            assert!(
                ctx.services().clipboard.uri_snapshot_untracked().is_some(),
                "archive URI must be written to clipboard (notice={:?})",
                ctx.chrome().notice.get_untracked()
            );

            // Navigate to local destination and paste -> extracts `picked.txt` directly (stripped).
            nav.open(Location::from(dest_for_test.as_path()));
            wait_for_ui(harness, "dest local dir loaded", |_| {
                ctx.read_untracked(|s| {
                    matches!(s.tab().contents, Contents::Directory)
                        && !s.tab().navigation.is_loading()
                })
            });
            let tab_id = ctx.read_untracked(|s| s.tab().id);
            let task_key = archive_task_key(tab_id);
            Dispatch(ctx).paste();
            wait_for_ui(harness, "pasted archive entry extracted", |h| {
                let _ = zgui::reactive::flush();
                let _ = h;
                dest_for_test.join("picked.txt").exists()
                    && !ctx.is_background_task_busy_untracked(&task_key)
            });
            assert_eq!(
                fs::read_to_string(dest_for_test.join("picked.txt")).expect("read picked"),
                "copied from archive"
            );
            assert!(!dest_for_test.join("other.txt").exists());
            assert!(!dest_for_test.join("a").exists());
        },
    );
}

#[test]
fn start_create_produces_zip_tar_zst_and_encrypted_7z_that_browse_cleanly() {
    let temp = tempfile::tempdir().expect("tempdir");
    let workspace = temp.path().join("ws");
    fs::create_dir_all(workspace.join("folder")).expect("create folder");
    fs::write(workspace.join("folder/readme.txt"), b"phase 2 create test").expect("write readme");
    let source = workspace.join("folder");

    let ws_for_test = workspace.clone();
    run_browser_harness(
        &workspace,
        (1100.0, 700.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        move |harness, browser| {
            let ctx = browser.context();
            wait_for_ui(harness, "initial ws loaded", |_| {
                ctx.read_untracked(|s| !s.tab().navigation.is_loading())
            });

            let tab_id = ctx.read_untracked(|s| s.tab().id);
            let task_key = archive_task_key(tab_id);

            // 1. Create `.zip`
            ArchiveOps(ctx).start_create(
                vec![source.clone()],
                ws_for_test.clone(),
                "out.zip".to_owned(),
                CreateOptions {
                    format: WriteFormat::Zip,
                    level: CompressionLevel::Fast,
                    password: None,
                    encrypt_filenames: false,
                },
            );
            let zip_path = ws_for_test.join("out.zip");
            wait_for_ui(harness, "out.zip created", |_| {
                zip_path.exists() && !ctx.is_background_task_busy_untracked(&task_key)
            });

            // 2. Create `.tar.zst`
            ArchiveOps(ctx).start_create(
                vec![source.clone()],
                ws_for_test.clone(),
                "out.tar.zst".to_owned(),
                CreateOptions {
                    format: WriteFormat::TarZst,
                    level: CompressionLevel::Normal,
                    password: None,
                    encrypt_filenames: false,
                },
            );
            let zst_path = ws_for_test.join("out.tar.zst");
            wait_for_ui(harness, "out.tar.zst created", |_| {
                zst_path.exists() && !ctx.is_background_task_busy_untracked(&task_key)
            });

            // 3. Create encrypted `.7z` with filename encryption
            ArchiveOps(ctx).start_create(
                vec![source],
                ws_for_test.clone(),
                "secret.7z".to_owned(),
                CreateOptions {
                    format: WriteFormat::SevenZ,
                    level: CompressionLevel::Fast,
                    password: Some("pw123!".to_owned()),
                    encrypt_filenames: true,
                },
            );
            let sevenz_path = ws_for_test.join("secret.7z");
            wait_for_ui(harness, "secret.7z created", |_| {
                sevenz_path.exists() && !ctx.is_background_task_busy_untracked(&task_key)
            });

            // Open newly created `.zip` and `.tar.zst` in Location::Archive.
            let nav = Navigator(ctx);
            for path in [&zip_path, &zst_path] {
                nav.open(Location::Archive(ArchiveAddress::root(path)));
                wait_for_ui(harness, "created archive browsable", |_| {
                    ctx.read_untracked(|s| {
                        matches!(s.tab().contents, Contents::Archive { .. })
                            && !s.tab().navigation.is_loading()
                            && s.tab().rows.iter().any(|r| r.label() == "folder")
                    })
                });
            }

            // Open encrypted `.7z` -> prompts for password, unlocks cleanly.
            nav.open(Location::Archive(ArchiveAddress::root(&sevenz_path)));
            wait_for_ui(harness, "encrypted 7z password prompt", |_| {
                matches!(
                    ctx.prompts().active().get_untracked(),
                    Prompt::ArchivePassword(_)
                )
            });
            let prompt_gen = ctx.prompts().generation().get_untracked();
            let respond = match ctx.prompts().active().get_untracked() {
                Prompt::ArchivePassword(req) => req.respond,
                _ => panic!("expected password prompt"),
            };
            assert!(
                ctx.prompts()
                    .close_if_current(prompt_gen, |p| matches!(p, Prompt::ArchivePassword(_)))
            );
            respond(Some("pw123!".to_owned()));
            wait_for_ui(harness, "encrypted 7z browsable after unlock", |_| {
                ctx.read_untracked(|s| {
                    matches!(s.tab().contents, Contents::Archive { .. })
                        && !s.tab().navigation.is_loading()
                        && s.tab().rows.iter().any(|r| r.label() == "folder")
                })
            });

            // Extract encrypted 7z with cached password cleared to verify extraction password retry.
            ctx.services().archives.clear_password(&sevenz_path);
            let extract_dest = ws_for_test.join("extracted-7z");
            fs::create_dir_all(&extract_dest).expect("create extract dest");
            ArchiveOps(ctx).start_extract_request(ExtractRequest {
                archive_path: sevenz_path,
                scope: ExtractScope::All,
                destination: ExtractDestination::Directory(extract_dest.clone()),
                password: None,
                conflict: ConflictPolicy::Rename,
            });
            wait_for_ui(harness, "extract prompts for password", |_| {
                matches!(
                    ctx.prompts().active().get_untracked(),
                    Prompt::ArchivePassword(_)
                )
            });
            let wrong_gen = ctx.prompts().generation().get_untracked();
            let wrong_respond = match ctx.prompts().active().get_untracked() {
                Prompt::ArchivePassword(req) => req.respond,
                _ => panic!("expected password prompt for extract"),
            };
            assert!(
                ctx.prompts()
                    .close_if_current(wrong_gen, |p| matches!(p, Prompt::ArchivePassword(_)))
            );
            wrong_respond(Some("nope".to_owned()));
            wait_for_ui(harness, "extract re-prompts on wrong password", |_| {
                matches!(
                    ctx.prompts().active().get_untracked(),
                    Prompt::ArchivePassword(ref req) if req.initial_error.is_some()
                )
            });
            let right_gen = ctx.prompts().generation().get_untracked();
            let right_respond = match ctx.prompts().active().get_untracked() {
                Prompt::ArchivePassword(req) => req.respond,
                _ => panic!("expected retry password prompt"),
            };
            assert!(
                ctx.prompts()
                    .close_if_current(right_gen, |p| matches!(p, Prompt::ArchivePassword(_)))
            );
            right_respond(Some("pw123!".to_owned()));
            wait_for_ui(harness, "encrypted 7z extracted after unlock", |_| {
                extract_dest.join("folder/readme.txt").exists()
            });
            assert_eq!(
                fs::read_to_string(extract_dest.join("folder/readme.txt")).expect("read extracted"),
                "phase 2 create test"
            );
        },
    );
}

#[test]
fn extract_here_conflict_dialog_resolves_merge_replace_rename_apply_all_and_abort() {
    let temp = tempfile::tempdir().expect("tempdir");
    let workspace = temp.path().join("ws");
    let src = temp.path().join("src");
    fs::create_dir_all(src.join("bundle")).expect("create bundle");
    fs::write(src.join("bundle/a.txt"), b"new-a").expect("write a");
    fs::write(src.join("bundle/b.txt"), b"new-b").expect("write b");
    fs::write(src.join("bundle/c.txt"), b"new-c").expect("write c");

    fs::create_dir_all(workspace.join("bundle")).expect("create existing bundle");
    fs::write(workspace.join("bundle/a.txt"), b"old-a").expect("write old a");
    fs::write(workspace.join("bundle/b.txt"), b"old-b").expect("write old b");
    fs::write(workspace.join("bundle/c.txt"), b"old-c").expect("write old c");

    let single_zip = workspace.join("single.zip");
    build_archive(&[src.join("bundle")], &single_zip, CreateOptions::default());

    let ws_for_test = workspace.clone();
    run_browser_harness(
        &workspace,
        (1100.0, 700.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        move |harness, browser| {
            let ctx = browser.context();
            wait_for_ui(harness, "initial ws loaded", |_| {
                ctx.read_untracked(|s| !s.tab().navigation.is_loading())
            });
            let tab_id = ctx.read_untracked(|s| s.tab().id);
            let task_key = archive_task_key(tab_id);

            // Extract single-root archive onto existing `bundle/` -> Merge, Replace a, Rename b, Skip c.
            ArchiveOps(ctx).extract_here(single_zip.clone());

            let answer_conflict =
                |harness: &mut _,
                 expected_kind: ConflictKind,
                 expected_name: &str,
                 resolution: ConflictResolution| {
                    wait_for_ui(harness, "conflict prompt shown", |_| {
                        matches!(
                            ctx.prompts().active().get_untracked(),
                            Prompt::Conflict { ref conflict, .. }
                                if conflict.kind == expected_kind
                                    && conflict.task.target_name == expected_name
                        )
                    });
                    let prompt_gen = ctx.prompts().generation().get_untracked();
                    let Prompt::Conflict { resolve, .. } = ctx.prompts().active().get_untracked()
                    else {
                        panic!("expected Conflict prompt");
                    };
                    assert!(
                        ctx.prompts()
                            .close_if_current(prompt_gen, |p| matches!(p, Prompt::Conflict { .. }))
                    );
                    resolve(resolution);
                };

            answer_conflict(
                harness,
                ConflictKind::DirectoryIntoDirectory,
                "bundle",
                ConflictResolution {
                    action: ConflictAction::Merge,
                    apply_to_all: false,
                },
            );
            answer_conflict(
                harness,
                ConflictKind::FileIntoFile,
                "a.txt",
                ConflictResolution {
                    action: ConflictAction::Replace,
                    apply_to_all: false,
                },
            );
            answer_conflict(
                harness,
                ConflictKind::FileIntoFile,
                "b.txt",
                ConflictResolution {
                    action: ConflictAction::Rename(std::ffi::OsString::from("b-renamed.txt")),
                    apply_to_all: false,
                },
            );
            answer_conflict(
                harness,
                ConflictKind::FileIntoFile,
                "c.txt",
                ConflictResolution {
                    action: ConflictAction::Skip,
                    apply_to_all: false,
                },
            );

            wait_for_ui(harness, "conflict extraction finished", |_| {
                !ctx.is_background_task_busy_untracked(&task_key)
            });
            assert_eq!(
                fs::read_to_string(ws_for_test.join("bundle/a.txt")).expect("read a"),
                "new-a"
            );
            assert_eq!(
                fs::read_to_string(ws_for_test.join("bundle/b.txt")).expect("read old b"),
                "old-b"
            );
            assert_eq!(
                fs::read_to_string(ws_for_test.join("bundle/b-renamed.txt")).expect("read new b"),
                "new-b"
            );
            assert_eq!(
                fs::read_to_string(ws_for_test.join("bundle/c.txt")).expect("read c"),
                "old-c"
            );

            // Second run: Merge, then Replace All applies to b.txt and c.txt without re-prompting.
            fs::write(ws_for_test.join("bundle/a.txt"), b"v2-a").expect("reset a");
            fs::write(ws_for_test.join("bundle/b.txt"), b"v2-b").expect("reset b");
            fs::write(ws_for_test.join("bundle/c.txt"), b"v2-c").expect("reset c");
            ArchiveOps(ctx).extract_here(single_zip.clone());
            answer_conflict(
                harness,
                ConflictKind::DirectoryIntoDirectory,
                "bundle",
                ConflictResolution {
                    action: ConflictAction::Merge,
                    apply_to_all: false,
                },
            );
            answer_conflict(
                harness,
                ConflictKind::FileIntoFile,
                "a.txt",
                ConflictResolution {
                    action: ConflictAction::Replace,
                    apply_to_all: true,
                },
            );
            wait_for_ui(harness, "replace-all extraction finished", |_| {
                !ctx.is_background_task_busy_untracked(&task_key)
            });
            assert_eq!(
                fs::read_to_string(ws_for_test.join("bundle/a.txt")).expect("read a"),
                "new-a"
            );
            assert_eq!(
                fs::read_to_string(ws_for_test.join("bundle/b.txt")).expect("read b"),
                "new-b"
            );
            assert_eq!(
                fs::read_to_string(ws_for_test.join("bundle/c.txt")).expect("read c"),
                "new-c"
            );

            // Third run: cancelling the prompt aborts cleanly.
            ArchiveOps(ctx).extract_here(single_zip);
            wait_for_ui(harness, "abort conflict prompt shown", |_| {
                matches!(
                    ctx.prompts().active().get_untracked(),
                    Prompt::Conflict { .. }
                )
            });
            ctx.cancel_prompt();
            wait_for_ui(harness, "aborted extraction finished", |_| {
                !ctx.is_background_task_busy_untracked(&task_key)
            });
            assert!(matches!(
                ctx.prompts().active().get_untracked(),
                Prompt::Closed
            ));
        },
    );
}

#[test]
fn cancelling_archive_task_while_conflict_dialog_is_open_unblocks_cleanly() {
    let temp = tempfile::tempdir().expect("tempdir");
    let workspace = temp.path().join("ws");
    let src = temp.path().join("src");
    fs::create_dir_all(src.join("bundle")).expect("create bundle");
    fs::write(src.join("bundle/item.txt"), b"incoming").expect("write item");
    fs::create_dir_all(workspace.join("bundle")).expect("create existing bundle");
    fs::write(workspace.join("bundle/item.txt"), b"existing").expect("write existing");

    let zip_path = workspace.join("cancel-test.zip");
    build_archive(&[src.join("bundle")], &zip_path, CreateOptions::default());

    let ws_for_test = workspace.clone();
    run_browser_harness(
        &workspace,
        (1100.0, 700.0),
        Snapshot::default(),
        |browser| AnyView::new(browser.view()),
        move |harness, browser| {
            let ctx = browser.context();
            wait_for_ui(harness, "initial ws loaded", |_| {
                ctx.read_untracked(|s| !s.tab().navigation.is_loading())
            });
            let tab_id = ctx.read_untracked(|s| s.tab().id);
            let task_key = archive_task_key(tab_id);

            ArchiveOps(ctx).extract_here(zip_path);
            wait_for_ui(harness, "conflict dialog open", |_| {
                matches!(
                    ctx.prompts().active().get_untracked(),
                    Prompt::Conflict { .. }
                )
            });
            assert!(ctx.cancel_background_task(&task_key));
            wait_for_ui(harness, "dialog dismissed and task released", |_| {
                matches!(ctx.prompts().active().get_untracked(), Prompt::Closed)
                    && !ctx.is_background_task_busy_untracked(&task_key)
            });
            assert_eq!(
                fs::read_to_string(ws_for_test.join("bundle/item.txt")).expect("read item"),
                "existing"
            );
        },
    );
}
