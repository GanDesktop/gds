use std::{collections::HashSet, fs};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{
    SearchQuery, SearchStats, SearchTreeKind, SearchUpdate, build_tree, coalesce_update, run_search,
};
use crate::entities::file::{
    columns::Column,
    directory::MimeGeneration,
    sorting::{Direction, Sort},
    ui::EntryPresentation,
};

fn collect_done(query: SearchQuery) -> (Vec<super::SearchHit>, SearchStats) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    run_search(query, MimeGeneration::fixture(), cancel, tx);
    let mut final_done = None;
    while let Ok(msg) = rx.try_recv() {
        if let SearchUpdate::Done { hits, stats } = msg {
            final_done = Some((hits, stats));
        }
    }
    final_done.expect("search should emit Done")
}

#[test]
fn unicode_and_cjk_fuzzy_matching_finds_nested_files_and_formats_relative_parent() {
    let root = tempfile::tempdir().expect("tempdir");
    let nested = root.path().join("项目/文档");
    fs::create_dir_all(&nested).expect("create nested dir");
    fs::write(nested.join("年度报告.md"), b"ok").expect("write cjk file");
    fs::write(root.path().join("readme.txt"), b"ok").expect("write root file");

    let (hits, stats) = collect_done(SearchQuery::new(root.path().to_path_buf(), "年报"));
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].entry.display_name, "年度报告.md");
    assert_eq!(hits[0].relative_parent, "项目/文档");
    assert!(stats.scanned >= 4);
    assert!(!stats.truncated);

    // Direct child of root has an empty relative_parent.
    let (root_hits, _) = collect_done(SearchQuery::new(root.path().to_path_buf(), "readme"));
    assert_eq!(root_hits.len(), 1);
    assert_eq!(root_hits[0].relative_parent, "");
}

#[test]
fn smart_case_respects_uppercase_and_matches_lowercase_insensitively() {
    let root = tempfile::tempdir().expect("tempdir");
    fs::write(root.path().join("Report.txt"), b"a").expect("write Upper");
    fs::write(root.path().join("report_lower.txt"), b"b").expect("write lower");

    let (lower_hits, _) = collect_done(SearchQuery::new(root.path().to_path_buf(), "report"));
    assert_eq!(lower_hits.len(), 2);

    let (upper_hits, _) = collect_done(SearchQuery::new(root.path().to_path_buf(), "Report"));
    assert_eq!(upper_hits.len(), 1);
    assert_eq!(upper_hits[0].entry.display_name, "Report.txt");
}

#[test]
fn glob_wildcards_match_filename_and_relative_paths() {
    let root = tempfile::tempdir().expect("tempdir");
    let src = root.path().join("src/nested");
    let docs = root.path().join("docs");
    fs::create_dir_all(&src).expect("create src");
    fs::create_dir_all(&docs).expect("create docs");
    fs::write(src.join("engine.rs"), b"").expect("write rs");
    fs::write(docs.join("guide.md"), b"").expect("write md");
    fs::write(docs.join("notes.rs"), b"").expect("write docs rs");

    let (rs_hits, _) = collect_done(SearchQuery::new(root.path().to_path_buf(), "*.rs"));
    assert_eq!(rs_hits.len(), 2);

    let (scoped_hits, _) = collect_done(SearchQuery::new(root.path().to_path_buf(), "src/*.rs"));
    assert_eq!(scoped_hits.len(), 1);
    assert_eq!(scoped_hits[0].entry.display_name, "engine.rs");
    assert_eq!(scoped_hits[0].relative_parent, "src/nested");
}

#[test]
fn multi_token_query_matches_relative_path() {
    let root = tempfile::tempdir().expect("tempdir");
    fs::create_dir_all(root.path().join("service/image")).expect("create service/image");
    fs::create_dir_all(root.path().join("other")).expect("create other");
    fs::write(root.path().join("service/image/metadata.rs"), b"").expect("write target");
    fs::write(root.path().join("other/metadata.rs"), b"").expect("write distractor");

    let (hits, _) = collect_done(SearchQuery::new(
        root.path().to_path_buf(),
        "image metadata",
    ));
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].relative_parent, "service/image");
    assert_eq!(hits[0].entry.display_name, "metadata.rs");
}

#[test]
fn hidden_and_gitignore_toggles_control_traversal() {
    let root = tempfile::tempdir().expect("tempdir");
    let hidden_dir = root.path().join(".secret");
    let target_dir = root.path().join("target");
    fs::create_dir_all(&hidden_dir).expect("create .secret");
    fs::create_dir_all(&target_dir).expect("create target");
    fs::write(root.path().join(".gitignore"), b"target/\n").expect("write .gitignore");
    fs::write(hidden_dir.join("token.txt"), b"").expect("write hidden file");
    fs::write(target_dir.join("token.txt"), b"").expect("write ignored file");
    fs::write(root.path().join("token.txt"), b"").expect("write visible file");

    // Default: hidden excluded, .gitignore NOT respected (file manager default).
    let (default_hits, _) = collect_done(SearchQuery::new(root.path().to_path_buf(), "token"));
    assert_eq!(default_hits.len(), 2);

    // Respect .gitignore: skips target/token.txt.
    let mut gitignore_query = SearchQuery::new(root.path().to_path_buf(), "token");
    gitignore_query.respect_gitignore = true;
    let (git_hits, _) = collect_done(gitignore_query);
    assert_eq!(git_hits.len(), 1);
    assert_eq!(git_hits[0].relative_parent, "");

    // Include hidden: finds .secret/token.txt too.
    let mut hidden_query = SearchQuery::new(root.path().to_path_buf(), "token");
    hidden_query.include_hidden = true;
    let (hidden_hits, _) = collect_done(hidden_query);
    assert_eq!(hidden_hits.len(), 3);
}

#[test]
fn dot_prefixed_search_root_still_searches_visible_children() {
    let outer = tempfile::tempdir().expect("tempdir");
    let dot_root = outer.path().join(".config-root");
    fs::create_dir_all(dot_root.join("sub")).expect("create dot root");
    fs::write(dot_root.join("sub/settings.toml"), b"").expect("write settings");

    let (hits, _) = collect_done(SearchQuery::new(dot_root, "settings"));
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].relative_parent, "sub");
}

#[cfg(unix)]
#[test]
fn symlink_loop_does_not_recurse_infinitely() {
    let root = tempfile::tempdir().expect("tempdir");
    let sub = root.path().join("sub");
    fs::create_dir_all(&sub).expect("create sub");
    fs::write(sub.join("needle.txt"), b"ok").expect("write needle");
    std::os::unix::fs::symlink(root.path(), sub.join("loop_back")).expect("create loop symlink");

    let (hits, _) = collect_done(SearchQuery::new(root.path().to_path_buf(), "needle"));
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].entry.display_name, "needle.txt");
}

#[test]
fn max_results_cap_sets_truncated_flag_and_bounds_output() {
    let root = tempfile::tempdir().expect("tempdir");
    for i in 0..25 {
        fs::write(root.path().join(format!("item_{i:02}.txt")), b"").expect("write item");
    }

    let mut query = SearchQuery::new(root.path().to_path_buf(), "item");
    query.max_results = 5;
    let (hits, stats) = collect_done(query);
    assert_eq!(hits.len(), 5);
    assert!(stats.truncated);
}

#[test]
fn pre_cancelled_token_aborts_immediately_without_emitting_done() {
    let root = tempfile::tempdir().expect("tempdir");
    fs::write(root.path().join("needle.txt"), b"").expect("write needle");

    let (tx, mut rx) = mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    cancel.cancel();
    run_search(
        SearchQuery::new(root.path().to_path_buf(), "needle"),
        MimeGeneration::fixture(),
        cancel,
        tx,
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn coalesce_update_keeps_latest_partial_and_promotes_terminal_done() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let first = SearchUpdate::Partial {
        hits: Vec::new(),
        stats: SearchStats {
            scanned: 10,
            matched: 1,
            truncated: false,
        },
    };
    tx.send(SearchUpdate::Partial {
        hits: Vec::new(),
        stats: SearchStats {
            scanned: 40,
            matched: 3,
            truncated: false,
        },
    })
    .expect("send partial");
    tx.send(SearchUpdate::Done {
        hits: Vec::new(),
        stats: SearchStats {
            scanned: 50,
            matched: 4,
            truncated: false,
        },
    })
    .expect("send done");

    let coalesced = coalesce_update(first, &mut rx);
    assert!(matches!(
        coalesced,
        SearchUpdate::Done {
            stats: SearchStats {
                scanned: 50,
                matched: 4,
                truncated: false
            },
            ..
        }
    ));
}

#[test]
fn compact_tree_compresses_single_child_container_chains() {
    let root = tempfile::tempdir().expect("tempdir");
    let leaf_dir = root.path().join("a/b/c");
    fs::create_dir_all(&leaf_dir).expect("create nested");
    fs::write(leaf_dir.join("leaf.txt"), b"x").expect("write leaf");
    fs::write(leaf_dir.join("other.txt"), b"y").expect("write other");

    let (hits, _) = collect_done(SearchQuery::new(root.path().to_path_buf(), ".txt"));
    let mime = MimeGeneration::fixture();
    let projection = build_tree(
        root.path(),
        &hits,
        &HashSet::new(),
        Sort::default(),
        &mime,
        EntryPresentation::detailed_type_sort_key,
    );

    assert_eq!(projection.matched_count, 2);
    assert_eq!(projection.foldable_dirs, vec![leaf_dir.clone()]);
    assert_eq!(projection.rows.len(), 3);
    assert_eq!(
        projection.rows[0].kind,
        SearchTreeKind::Container {
            label: "a/b/c".to_owned(),
            descendant_hits: 2,
        }
    );
    assert_eq!(projection.rows[0].depth, 0);
    assert_eq!(projection.rows[0].parent_index, None);
    assert_eq!(projection.rows[0].entry.path, leaf_dir);

    assert_eq!(projection.rows[1].kind, SearchTreeKind::File);
    assert_eq!(projection.rows[1].depth, 1);
    assert_eq!(projection.rows[1].parent_index, Some(0));
    assert_eq!(projection.rows[1].entry.display_name, "leaf.txt");

    assert_eq!(projection.rows[2].kind, SearchTreeKind::File);
    assert_eq!(projection.rows[2].depth, 1);
    assert_eq!(projection.rows[2].parent_index, Some(0));
    assert_eq!(projection.rows[2].entry.display_name, "other.txt");
}

#[test]
fn compact_tree_stops_compression_at_branches_and_matched_dirs() {
    let root = tempfile::tempdir().expect("tempdir");
    let pages = root.path().join("src/pages");
    let workspace = pages.join("workspace");
    let other = root.path().join("src/other");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::create_dir_all(&other).expect("create other");
    fs::write(workspace.join("pages_view.rs"), b"view").expect("write pages_view");
    fs::write(other.join("pages_other.rs"), b"other").expect("write pages_other");

    // Matches: directory `src/pages`, file `src/pages/workspace/pages_view.rs`, file `src/other/pages_other.rs`.
    let (hits, _) = collect_done(SearchQuery::new(root.path().to_path_buf(), "pages"));
    let mime = MimeGeneration::fixture();
    let projection = build_tree(
        root.path(),
        &hits,
        &HashSet::new(),
        Sort::default(),
        &mime,
        EntryPresentation::detailed_type_sort_key,
    );

    assert_eq!(projection.matched_count, 3);
    assert_eq!(projection.rows.len(), 6);

    // `src` cannot merge because it branches into `other` and `pages`.
    assert_eq!(
        projection.rows[0].kind,
        SearchTreeKind::Container {
            label: "src".to_owned(),
            descendant_hits: 3,
        }
    );
    assert_eq!(projection.rows[0].depth, 0);

    // Directories sorted alphabetically: `other`, then `pages`.
    assert_eq!(
        projection.rows[1].kind,
        SearchTreeKind::Container {
            label: "other".to_owned(),
            descendant_hits: 1,
        }
    );
    assert_eq!(projection.rows[1].depth, 1);
    assert_eq!(projection.rows[1].parent_index, Some(0));

    assert_eq!(projection.rows[2].kind, SearchTreeKind::File);
    assert_eq!(projection.rows[2].entry.display_name, "pages_other.rs");
    assert_eq!(projection.rows[2].depth, 2);
    assert_eq!(projection.rows[2].parent_index, Some(1));

    // `pages` is a MatchedDir and stops compression even though it has a single child container `workspace`.
    assert_eq!(
        projection.rows[3].kind,
        SearchTreeKind::MatchedDir {
            descendant_hits: 1,
            has_children: true,
        }
    );
    assert_eq!(projection.rows[3].entry.path, pages);
    assert_eq!(projection.rows[3].depth, 1);
    assert_eq!(projection.rows[3].parent_index, Some(0));

    assert_eq!(
        projection.rows[4].kind,
        SearchTreeKind::Container {
            label: "workspace".to_owned(),
            descendant_hits: 1,
        }
    );
    assert_eq!(projection.rows[4].depth, 2);
    assert_eq!(projection.rows[4].parent_index, Some(3));

    assert_eq!(projection.rows[5].kind, SearchTreeKind::File);
    assert_eq!(projection.rows[5].entry.display_name, "pages_view.rs");
    assert_eq!(projection.rows[5].depth, 3);
    assert_eq!(projection.rows[5].parent_index, Some(4));
}

#[test]
fn compact_tree_folding_hides_descendants_while_retaining_counts_and_foldable_dirs() {
    let root = tempfile::tempdir().expect("tempdir");
    let left = root.path().join("pkg/alpha");
    let right = root.path().join("pkg/beta");
    fs::create_dir_all(&left).expect("create alpha");
    fs::create_dir_all(&right).expect("create beta");
    fs::write(left.join("hit_a.txt"), b"a").expect("write a");
    fs::write(right.join("hit_b.txt"), b"b").expect("write b");

    let (hits, _) = collect_done(SearchQuery::new(root.path().to_path_buf(), "hit_"));
    let mime = MimeGeneration::fixture();
    let mut collapsed = HashSet::new();
    collapsed.insert(root.path().join("pkg"));

    let projection = build_tree(
        root.path(),
        &hits,
        &collapsed,
        Sort::default(),
        &mime,
        EntryPresentation::detailed_type_sort_key,
    );

    assert_eq!(projection.matched_count, 2);
    assert_eq!(projection.rows.len(), 1);
    assert!(projection.rows[0].collapsed);
    assert_eq!(
        projection.rows[0].kind,
        SearchTreeKind::Container {
            label: "pkg".to_owned(),
            descendant_hits: 2,
        }
    );
    // All foldable directories (including collapsed descendants) stay tracked for collapse/expand all.
    assert_eq!(
        projection.foldable_dirs,
        vec![root.path().join("pkg"), left, right]
    );
}

#[test]
fn compact_tree_sorts_sibling_files_within_each_folder() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("logs/daily");
    fs::create_dir_all(&dir).expect("create dir");
    fs::write(dir.join("small.log"), b"ab").expect("write small");
    fs::write(dir.join("large.log"), vec![b'x'; 256]).expect("write large");

    let (hits, _) = collect_done(SearchQuery::new(root.path().to_path_buf(), ".log"));
    let mime = MimeGeneration::fixture();
    let sort = Sort {
        key: Column::Size,
        direction: Direction::Descending,
    };
    let projection = build_tree(
        root.path(),
        &hits,
        &HashSet::new(),
        sort,
        &mime,
        EntryPresentation::detailed_type_sort_key,
    );

    assert_eq!(projection.rows.len(), 3);
    assert_eq!(projection.rows[1].entry.display_name, "large.log");
    assert_eq!(projection.rows[2].entry.display_name, "small.log");
}
