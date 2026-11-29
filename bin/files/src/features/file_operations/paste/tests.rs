use std::{ffi::OsString, fs, os::unix::fs::symlink};
use tokio_util::sync::CancellationToken;

use super::{
    ConflictAction, ConflictKind, ConflictResolution, Inspection, PassOutcome, PasteJob, transfer,
};

fn run_to_completion(mut job: PasteJob) -> super::Summary {
    loop {
        match job.inspect() {
            Inspection::Ready(mut ready) => {
                let batch = ready.prepare_batch().expect("prepare batch");
                let report = batch.execute();
                match ready.apply_pass(report) {
                    PassOutcome::Completed(mut done) => {
                        done.cleanup_merged_sources();
                        return done.into_summary(None);
                    }
                    PassOutcome::RetryConflict(next) => job = next,
                }
            }
            Inspection::Done(done) => return done.into_summary(None),
            Inspection::Cancelled(done) => return done.into_summary(None),
            Inspection::Conflict { .. } => panic!("unexpected unresolved conflict"),
            Inspection::Failed { error, .. } => panic!("inspection failed: {error}"),
        }
    }
}

#[test]
fn same_directory_copy_auto_renames_files_and_folders_without_prompting() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("workspace");
    fs::create_dir_all(dir.join("Docs")).expect("create Docs");
    fs::write(dir.join("Docs/a.txt"), b"inside").expect("write Docs/a.txt");
    fs::write(dir.join("report.pdf"), b"pdf").expect("write report.pdf");

    let job = PasteJob::new(
        dir.clone(),
        transfer::Mode::Copy,
        vec![dir.join("report.pdf"), dir.join("Docs")],
    );
    let summary = run_to_completion(job);
    assert!(summary.failures.is_empty());
    assert_eq!(summary.succeeded.len(), 2);
    assert!(!summary.requires_history_reset());
    assert_eq!(
        fs::read(dir.join("report (2).pdf")).expect("copied pdf"),
        b"pdf"
    );
    assert_eq!(
        fs::read(dir.join("Docs (2)/a.txt")).expect("copied folder"),
        b"inside"
    );
}

#[test]
fn file_conflict_supports_replace_rename_skip_and_apply_to_all() {
    let root = tempfile::tempdir().expect("tempdir");
    let src = root.path().join("src");
    let dst = root.path().join("dst");
    fs::create_dir_all(&src).expect("src");
    fs::create_dir_all(&dst).expect("dst");

    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(src.join(name), format!("new-{name}")).expect("write src");
        fs::write(dst.join(name), format!("old-{name}")).expect("write dst");
    }

    // 1. Replace a.txt, Rename b.txt -> b-alt.txt, Skip c.txt.
    let mut job = PasteJob::new(
        dst.clone(),
        transfer::Mode::Copy,
        vec![src.join("a.txt"), src.join("b.txt"), src.join("c.txt")],
    );

    let Inspection::Conflict {
        job: mut next,
        conflict,
    } = job.inspect()
    else {
        panic!("expected conflict for a.txt");
    };
    assert_eq!(conflict.kind, ConflictKind::FileIntoFile);
    assert!(conflict.has_more_conflicts_possible);
    assert!(conflict.existing.snapshot.is_some());
    next.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Replace,
            apply_to_all: false,
        },
    );
    job = next;

    let Inspection::Conflict {
        job: mut next,
        conflict,
    } = job.inspect()
    else {
        panic!("expected conflict for b.txt");
    };
    next.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Rename(OsString::from("b-alt.txt")),
            apply_to_all: false,
        },
    );
    job = next;

    let Inspection::Conflict {
        job: mut next,
        conflict,
    } = job.inspect()
    else {
        panic!("expected conflict for c.txt");
    };
    assert!(!conflict.has_more_conflicts_possible);
    next.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Skip,
            apply_to_all: false,
        },
    );

    let summary = run_to_completion(next);
    assert!(summary.failures.is_empty());
    assert_eq!(summary.succeeded.len(), 2);
    assert_eq!(summary.skipped, 1);
    assert!(summary.requires_history_reset());
    assert_eq!(
        fs::read_to_string(dst.join("a.txt")).expect("read a.txt"),
        "new-a.txt"
    );
    assert_eq!(
        fs::read_to_string(dst.join("b.txt")).expect("read b.txt"),
        "old-b.txt"
    );
    assert_eq!(
        fs::read_to_string(dst.join("b-alt.txt")).expect("read b-alt.txt"),
        "new-b.txt"
    );
    assert_eq!(
        fs::read_to_string(dst.join("c.txt")).expect("read c.txt"),
        "old-c.txt"
    );

    // 2. Replace all overwrites all remaining files without prompting a second time.
    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(dst.join(name), format!("reset-{name}")).expect("reset dst");
    }
    let job2 = PasteJob::new(
        dst.clone(),
        transfer::Mode::Copy,
        vec![src.join("a.txt"), src.join("b.txt"), src.join("c.txt")],
    );
    let Inspection::Conflict {
        job: mut next2,
        conflict,
    } = job2.inspect()
    else {
        panic!("expected first conflict");
    };
    next2.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Replace,
            apply_to_all: true,
        },
    );
    let summary2 = run_to_completion(next2);
    assert_eq!(summary2.succeeded.len(), 3);
    assert_eq!(
        fs::read_to_string(dst.join("c.txt")).expect("read replaced c.txt"),
        "new-c.txt"
    );
}

#[test]
fn folder_merge_expands_recursively_prompts_inner_files_and_cleans_moved_sources() {
    let root = tempfile::tempdir().expect("tempdir");
    let src = root.path().join("src");
    let dst = root.path().join("dst");

    // Source tree: Project/{only_src.txt, shared.txt, sub/{nested_new.txt, nested_hit.txt}}
    fs::create_dir_all(src.join("Project/sub")).expect("src tree");
    fs::write(src.join("Project/only_src.txt"), b"from-src").expect("only_src");
    fs::write(src.join("Project/shared.txt"), b"new-shared").expect("shared");
    fs::write(src.join("Project/sub/nested_new.txt"), b"nested-new").expect("nested_new");
    fs::write(src.join("Project/sub/nested_hit.txt"), b"nested-src").expect("nested_hit");

    // Dest tree: Project/{only_dst.txt, shared.txt, sub/{nested_dst.txt, nested_hit.txt}}
    fs::create_dir_all(dst.join("Project/sub")).expect("dst tree");
    fs::write(dst.join("Project/only_dst.txt"), b"from-dst").expect("only_dst");
    fs::write(dst.join("Project/shared.txt"), b"old-shared").expect("old shared");
    fs::write(dst.join("Project/sub/nested_dst.txt"), b"nested-dst").expect("nested_dst");
    fs::write(dst.join("Project/sub/nested_hit.txt"), b"nested-old").expect("nested_old");

    // Move Project into dst: Merge + apply_to_all should auto-merge `sub/` while STILL
    // prompting for `shared.txt` and `nested_hit.txt`!
    let job = PasteJob::new(dst.clone(), transfer::Mode::Move, vec![src.join("Project")]);
    let Inspection::Conflict { mut job, conflict } = job.inspect() else {
        panic!("expected DirectoryIntoDirectory conflict on Project");
    };
    assert_eq!(conflict.kind, ConflictKind::DirectoryIntoDirectory);
    assert!(conflict.has_more_conflicts_possible);
    job.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Merge,
            apply_to_all: true,
        },
    );

    // First inner file conflict: shared.txt -> Replace (single)
    let Inspection::Conflict { mut job, conflict } = job.inspect() else {
        panic!("expected inner file conflict on shared.txt");
    };
    assert_eq!(conflict.kind, ConflictKind::FileIntoFile);
    assert_eq!(conflict.task.target_name, OsString::from("shared.txt"));
    job.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Replace,
            apply_to_all: false,
        },
    );

    // `sub/` auto-merged because dir_all == Merge; next prompt must be `nested_hit.txt`!
    // Skip `nested_hit.txt` so `src/Project/sub/nested_hit.txt` remains preserved on disk.
    let Inspection::Conflict { mut job, conflict } = job.inspect() else {
        panic!("expected inner file conflict on nested_hit.txt");
    };
    assert_eq!(conflict.kind, ConflictKind::FileIntoFile);
    assert_eq!(conflict.task.target_name, OsString::from("nested_hit.txt"));
    job.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Skip,
            apply_to_all: false,
        },
    );

    let summary = run_to_completion(job);
    assert!(summary.failures.is_empty());
    assert_eq!(summary.merged_dirs, 2);
    assert_eq!(summary.skipped, 1);
    assert!(summary.requires_history_reset());
    // Destination keeps original files + newly moved files + replaced shared.txt.
    assert_eq!(
        fs::read(dst.join("Project/only_dst.txt")).expect("only_dst"),
        b"from-dst"
    );
    assert_eq!(
        fs::read(dst.join("Project/only_src.txt")).expect("only_src"),
        b"from-src"
    );
    assert_eq!(
        fs::read(dst.join("Project/shared.txt")).expect("shared"),
        b"new-shared"
    );
    assert_eq!(
        fs::read(dst.join("Project/sub/nested_new.txt")).expect("nested_new"),
        b"nested-new"
    );
    assert_eq!(
        fs::read(dst.join("Project/sub/nested_dst.txt")).expect("nested_dst"),
        b"nested-dst"
    );
    assert_eq!(
        fs::read(dst.join("Project/sub/nested_hit.txt")).expect("nested_hit"),
        b"nested-old"
    );
    // Because nested_hit.txt was skipped, src/Project/sub must stay intact with that file!
    assert!(src.join("Project/sub/nested_hit.txt").exists());
    assert!(!src.join("Project/only_src.txt").exists());
    assert!(summary.cut_completed.is_empty());

    // Now move a second folder where ALL files succeed -> empty source dir is cleaned up!
    fs::create_dir_all(src.join("Clean/inner")).expect("src clean");
    fs::write(src.join("Clean/inner/f.txt"), b"ok").expect("clean f");
    fs::create_dir_all(dst.join("Clean/inner")).expect("dst clean");
    let job2 = PasteJob::new(dst.clone(), transfer::Mode::Move, vec![src.join("Clean")]);
    let Inspection::Conflict {
        job: mut job2,
        conflict,
    } = job2.inspect()
    else {
        panic!("expected Clean dir conflict");
    };
    job2.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Merge,
            apply_to_all: true,
        },
    );
    let summary2 = run_to_completion(job2);
    assert!(summary2.failures.is_empty());
    assert!(!src.join("Clean").exists());
    assert_eq!(summary2.cut_completed, vec![src.join("Clean")]);
    assert_eq!(
        fs::read(dst.join("Clean/inner/f.txt")).expect("moved nested file"),
        b"ok"
    );
}

#[test]
fn type_mismatch_and_symlink_to_dir_never_merge_or_replace() {
    let root = tempfile::tempdir().expect("tempdir");
    let src = root.path().join("src");
    let dst = root.path().join("dst");
    let real_target = root.path().join("real-target");
    fs::create_dir_all(&src).expect("src");
    fs::create_dir_all(&dst).expect("dst");
    fs::create_dir_all(&real_target).expect("real_target");

    // 1. Symlink pointing to a directory vs real directory -> TypeMismatch (never merge!).
    symlink(&real_target, src.join("linkdir")).expect("symlink");
    fs::create_dir_all(dst.join("linkdir")).expect("dst dir");

    // 2. Regular file vs real directory -> TypeMismatch even after Replace-all!
    fs::write(src.join("a.txt"), b"new").expect("src a.txt");
    fs::write(dst.join("a.txt"), b"old").expect("dst a.txt");
    fs::write(src.join("collide"), b"file").expect("src collide");
    fs::create_dir_all(dst.join("collide")).expect("dst collide dir");

    let job = PasteJob::new(
        dst.clone(),
        transfer::Mode::Copy,
        vec![src.join("a.txt"), src.join("linkdir"), src.join("collide")],
    );

    let Inspection::Conflict { mut job, conflict } = job.inspect() else {
        panic!("expected FileIntoFile on a.txt");
    };
    assert_eq!(conflict.kind, ConflictKind::FileIntoFile);
    job.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Replace,
            apply_to_all: true,
        },
    );

    // Even with Replace-all active, symlink-to-dir vs dir MUST still prompt as TypeMismatch!
    let Inspection::Conflict { mut job, conflict } = job.inspect() else {
        panic!("expected TypeMismatch on linkdir");
    };
    assert_eq!(conflict.kind, ConflictKind::TypeMismatch);
    job.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Skip,
            apply_to_all: false,
        },
    );

    // And file vs dir MUST still prompt as TypeMismatch!
    let Inspection::Conflict { mut job, conflict } = job.inspect() else {
        panic!("expected TypeMismatch on collide");
    };
    assert_eq!(conflict.kind, ConflictKind::TypeMismatch);
    job.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Skip,
            apply_to_all: false,
        },
    );

    let summary = run_to_completion(job);
    assert_eq!(summary.succeeded.len(), 1);
    assert_eq!(summary.skipped, 2);
    assert!(dst.join("collide").is_dir());
}

#[test]
fn apply_to_all_keep_both_and_skip_stay_isolated_per_conflict_kind() {
    let root = tempfile::tempdir().expect("tempdir");
    let src = root.path().join("src");
    let dst = root.path().join("dst");
    fs::create_dir_all(src.join("FolderA")).expect("src FolderA");
    fs::create_dir_all(dst.join("FolderA")).expect("dst FolderA");
    fs::write(src.join("FolderA/inside.txt"), b"inside-a").expect("src inside");
    fs::write(src.join("a.txt"), b"new-a").expect("src a");
    fs::write(dst.join("a.txt"), b"old-a").expect("dst a");
    fs::write(src.join("archive.tar.gz"), b"new-tgz").expect("src tgz");
    fs::write(dst.join("archive.tar.gz"), b"old-tgz").expect("dst tgz");
    fs::write(src.join("clash"), b"file-clash").expect("src clash");
    fs::create_dir_all(dst.join("clash")).expect("dst clash dir");

    // 1. Keep-both (AutoRename) + apply_to_all on FileIntoFile renames all remaining files
    //    (including compound .tar.gz) while STILL prompting for FolderA and clash!
    let job = PasteJob::new(
        dst.clone(),
        transfer::Mode::Copy,
        vec![
            src.join("a.txt"),
            src.join("archive.tar.gz"),
            src.join("FolderA"),
            src.join("clash"),
        ],
    );
    let Inspection::Conflict { mut job, conflict } = job.inspect() else {
        panic!("expected FileIntoFile on a.txt");
    };
    assert_eq!(conflict.kind, ConflictKind::FileIntoFile);
    let suggestion = conflict.suggestion.clone();
    job.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Rename(suggestion),
            apply_to_all: true,
        },
    );

    // archive.tar.gz auto-renamed silently; next conflict MUST be FolderA!
    let Inspection::Conflict { mut job, conflict } = job.inspect() else {
        panic!("expected DirectoryIntoDirectory on FolderA despite file keep-both");
    };
    assert_eq!(conflict.kind, ConflictKind::DirectoryIntoDirectory);
    assert_eq!(conflict.task.target_name, OsString::from("FolderA"));
    job.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Skip,
            apply_to_all: true,
        },
    );

    // Folder Skip-all MUST NOT skip TypeMismatch on `clash`!
    let Inspection::Conflict { mut job, conflict } = job.inspect() else {
        panic!("expected TypeMismatch on clash despite file keep-both and dir skip-all");
    };
    assert_eq!(conflict.kind, ConflictKind::TypeMismatch);
    assert_eq!(conflict.task.target_name, OsString::from("clash"));
    job.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Skip,
            apply_to_all: false,
        },
    );

    let summary = run_to_completion(job);
    assert!(summary.failures.is_empty());
    assert_eq!(summary.succeeded.len(), 2);
    assert_eq!(summary.skipped, 2);
    assert_eq!(
        fs::read(dst.join("a (2).txt")).expect("auto-renamed a.txt"),
        b"new-a"
    );
    assert_eq!(
        fs::read(dst.join("archive (2).tar.gz")).expect("auto-renamed archive.tar.gz"),
        b"new-tgz"
    );
    assert!(!dst.join("FolderA/inside.txt").exists());

    // 2. Skip + apply_to_all on FileIntoFile skips remaining files while STILL prompting for
    //    FolderA!
    let job2 = PasteJob::new(
        dst.clone(),
        transfer::Mode::Copy,
        vec![
            src.join("a.txt"),
            src.join("archive.tar.gz"),
            src.join("FolderA"),
        ],
    );
    let Inspection::Conflict {
        job: mut job2,
        conflict,
    } = job2.inspect()
    else {
        panic!("expected FileIntoFile on a.txt");
    };
    job2.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Skip,
            apply_to_all: true,
        },
    );
    let Inspection::Conflict {
        job: mut job2,
        conflict,
    } = job2.inspect()
    else {
        panic!("expected DirectoryIntoDirectory on FolderA despite file skip-all");
    };
    assert_eq!(conflict.kind, ConflictKind::DirectoryIntoDirectory);
    let dir_suggestion = conflict.suggestion.clone();
    job2.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Rename(dir_suggestion),
            apply_to_all: false,
        },
    );
    let summary2 = run_to_completion(job2);
    assert!(summary2.failures.is_empty());
    assert_eq!(summary2.skipped, 2);
    assert_eq!(
        fs::read(dst.join("FolderA (2)/inside.txt")).expect("renamed FolderA"),
        b"inside-a"
    );
}

#[test]
fn replace_approval_re_prompts_when_destination_changes_before_commit() {
    let root = tempfile::tempdir().expect("tempdir");
    let src = root.path().join("src");
    let dst = root.path().join("dst");
    fs::create_dir_all(&src).expect("src");
    fs::create_dir_all(&dst).expect("dst");
    fs::write(src.join("notes.txt"), b"incoming").expect("write src");
    fs::write(dst.join("notes.txt"), b"old-v1").expect("write dst");

    let job = PasteJob::new(
        dst.clone(),
        transfer::Mode::Copy,
        vec![src.join("notes.txt")],
    );
    let Inspection::Conflict { mut job, conflict } = job.inspect() else {
        panic!("expected conflict");
    };
    assert_eq!(conflict.kind, ConflictKind::FileIntoFile);
    job.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Replace,
            apply_to_all: false,
        },
    );
    let Inspection::Ready(mut ready) = job.inspect() else {
        panic!("expected ready batch after replace approval");
    };
    let batch = ready.prepare_batch().expect("prepare batch");

    // Mutate the destination concurrently before execution commits.
    fs::write(dst.join("notes.txt"), b"concurrently-written-v2").expect("concurrent write");

    let report = batch.execute();
    let PassOutcome::RetryConflict(retry_job) = ready.apply_pass(report) else {
        panic!("expected RetryConflict when destination changed after approval");
    };
    assert_eq!(
        fs::read(dst.join("notes.txt")).expect("concurrent destination preserved"),
        b"concurrently-written-v2"
    );

    // Re-inspection must present a fresh conflict bound to the new content.
    let Inspection::Conflict {
        mut job,
        conflict: fresh,
    } = retry_job.inspect()
    else {
        panic!("expected fresh conflict prompt");
    };
    assert_eq!(fresh.kind, ConflictKind::FileIntoFile);
    assert_eq!(
        fresh.existing.size,
        Some(b"concurrently-written-v2".len() as u64)
    );
    job.resolve_conflict(
        fresh,
        ConflictResolution {
            action: ConflictAction::Skip,
            apply_to_all: false,
        },
    );
    let summary = run_to_completion(job);
    assert_eq!(summary.skipped, 1);
    assert!(summary.succeeded.is_empty());
    assert!(!summary.requires_history_reset());
    assert_eq!(
        fs::read(dst.join("notes.txt")).expect("still preserved after skip"),
        b"concurrently-written-v2"
    );
}

#[test]
fn move_onto_hard_link_is_classified_as_same_entry_and_never_falsely_completes() {
    let root = tempfile::tempdir().expect("tempdir");
    let src = root.path().join("src");
    let dst = root.path().join("dst");
    fs::create_dir_all(&src).expect("src");
    fs::create_dir_all(&dst).expect("dst");
    let src_file = src.join("shared.txt");
    let dst_link = dst.join("shared.txt");
    fs::write(&src_file, b"shared-inode").expect("write src");
    fs::hard_link(&src_file, &dst_link).expect("create hard link");

    let job = PasteJob::new(dst.clone(), transfer::Mode::Move, vec![src_file.clone()]);
    let Inspection::Conflict { mut job, conflict } = job.inspect() else {
        panic!("expected SameEntry conflict for hard link move");
    };
    assert_eq!(conflict.kind, ConflictKind::SameEntry);

    // Even if a caller sends Skip, both links remain intact and cut_completed stays empty.
    job.resolve_conflict(
        conflict,
        ConflictResolution {
            action: ConflictAction::Skip,
            apply_to_all: false,
        },
    );
    let summary = run_to_completion(job);
    assert_eq!(summary.skipped, 1);
    assert!(summary.succeeded.is_empty());
    assert!(summary.cut_completed.is_empty());
    assert!(!summary.requires_history_reset());
    assert!(src_file.exists());
    assert!(dst_link.exists());
}

#[test]
fn inspect_cancellable_stops_immediately_on_cancelled_token() {
    let root = tempfile::tempdir().expect("tempdir");
    let src = root.path().join("src");
    let dst = root.path().join("dst");
    fs::create_dir_all(&src).expect("src");
    fs::create_dir_all(&dst).expect("dst");
    fs::write(src.join("a.txt"), b"a").expect("write a");

    let cancel = CancellationToken::new();
    cancel.cancel();
    let job = PasteJob::new(dst, transfer::Mode::Copy, vec![src.join("a.txt")]);
    match job.inspect_cancellable(&cancel) {
        Inspection::Cancelled(done) => {
            let summary = done.into_summary(None);
            assert!(summary.cancelled);
            assert!(summary.succeeded.is_empty());
        }
        other => panic!(
            "expected Inspection::Cancelled, got {:?}",
            std::mem::discriminant(&other)
        ),
    }
}
