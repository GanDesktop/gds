//! Mechanical architecture, dependency-isolation, reactive-safety, CSS visual-language,
//! and repository-hygiene invariants for GDS.
//!
//! Run with:
//! `cargo test --locked --test architecture_invariants`

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::Value as JsonValue;
use toml::Value as TomlValue;

const ACTIVE_GUI_APPS: &[&str] = &["files", "images", "mail", "calendar"];
const ACTIVE_BINS: &[&str] = &[
    "gds-files",
    "gds-images",
    "gds-mail",
    "gds-calendar",
    "xdg-desktop-portal-gds",
];
const EXCLUDED_UNMIGRATED_BINS: &[&str] = &["gds-agents", "gds-nixes"];

/// Explicit `[patch.crates-io]` registry with retirement conditions in code so this invariant
/// stays self-contained even when optional documentation files are pruned.
const ALLOWED_CRATES_IO_PATCHES: &[(&str, &str)] = &[
    (
        "rustix",
        "GanDesktop/rustix fork for FreeBSD renameat_with / RenameFlags until upstream PR #1751 ships",
    ),
    (
        "debug_timer",
        "Deduplicate debug_timer 0.1.3 between crates.io and GanDesktop/blitz for Nix importCargoLock",
    ),
];

/// Exact shrinking debt ratchet for `bin/mail` (merged before mechanical FSD enforcement).
/// Any new violation fails immediately; fixing an existing violation also fails until its
/// retired entry is removed from this table.
const MAIL_FSD_DEBT: &[&str] = &[
    "layer-inversion: entities/calendar/tests.rs -> features/calendar",
    "layer-inversion: entities/message/mime/tests.rs -> features/render",
    "layer-inversion: pages/mailbox/e2e/driver.rs -> app/desktop",
    "peer-slice: entities/calendar -> entities/identity",
    "peer-slice: entities/calendar -> entities/message",
    "peer-slice: entities/contacts -> entities/identity",
    "peer-slice: entities/message -> entities/calendar",
    "peer-slice: entities/message -> entities/receipts",
    "peer-slice: entities/outbox -> entities/calendar",
    "peer-slice: entities/outbox -> entities/cloud",
    "peer-slice: entities/receipts -> entities/message",
    "peer-slice: entities/sieve -> entities/accounts",
    "peer-slice: entities/workspace -> entities/inbox",
    "peer-slice: features/accounts -> features/transport",
    "peer-slice: features/accounts -> features/workspace",
    "peer-slice: features/calendar -> features/identities",
    "peer-slice: features/calendar -> features/transport",
    "peer-slice: features/contacts -> features/transport",
    "peer-slice: features/conversations -> features/workspace",
    "peer-slice: features/draft -> features/transport",
    "peer-slice: features/privacy -> features/render",
    "peer-slice: features/protection -> features/openpgp",
    "peer-slice: features/protection -> features/smime",
    "peer-slice: features/reminders -> features/workspace",
    "peer-slice: features/search -> features/transport",
    "peer-slice: features/snippets -> features/draft",
    "peer-slice: features/snippets -> features/transport",
    "peer-slice: features/transport -> features/protection",
    "deep-cross-slice: features/accounts/oauth.rs -> entities::accounts::credentials::oauth",
    "deep-cross-slice: features/transport/pop3.rs -> entities::accounts::credentials::pop3",
];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read_text(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

fn parse_cargo_toml() -> TomlValue {
    let path = repo_root().join("Cargo.toml");
    let raw = read_text(&path);
    toml::from_str(&raw).unwrap_or_else(|err| panic!("failed to parse Cargo.toml: {err}"))
}

fn rel_display(path: &Path) -> String {
    let root = repo_root();
    path.strip_prefix(&root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn collect_files_with_ext(root: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if !root.exists() {
        return out;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir)
            .unwrap_or_else(|err| panic!("failed to read dir {}: {err}", dir.display()));
        for entry in entries {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if path.is_dir() {
                if matches!(
                    name_str.as_ref(),
                    "target" | ".git" | "node_modules" | "__pycache__" | ".venv"
                ) {
                    continue;
                }
                stack.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some(ext) {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn run_cargo_metadata(features: &str) -> JsonValue {
    let mut cmd = Command::new(env!("CARGO"));
    cmd.current_dir(repo_root())
        .args(["metadata", "--format-version", "1", "--locked"])
        .arg("--no-default-features");
    if !features.is_empty() {
        cmd.args(["--features", features]);
    }
    let output = cmd.output().expect("failed to execute cargo metadata");
    assert!(
        output.status.success(),
        "cargo metadata --features {features} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("invalid JSON from cargo metadata")
}

struct NormalGraph {
    root_id: String,
    names: BTreeMap<String, String>,
    normal_edges: BTreeMap<String, Vec<String>>,
}

fn build_normal_graph(meta: &JsonValue) -> NormalGraph {
    let mut names = BTreeMap::new();
    for pkg in meta["packages"]
        .as_array()
        .expect("metadata.packages array")
    {
        let id = pkg["id"].as_str().expect("package id").to_owned();
        let name = pkg["name"].as_str().expect("package name").to_owned();
        names.insert(id, name);
    }

    let resolve = &meta["resolve"];
    let root_id = resolve["root"].as_str().expect("resolve.root").to_owned();

    let mut normal_edges = BTreeMap::new();
    for node in resolve["nodes"].as_array().expect("resolve.nodes array") {
        let id = node["id"].as_str().expect("node id").to_owned();
        let mut children = Vec::new();
        for dep in node["deps"].as_array().expect("node deps array") {
            let is_normal = dep["dep_kinds"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|k| k["kind"].is_null()));
            if is_normal {
                children.push(dep["pkg"].as_str().expect("dep pkg").to_owned());
            }
        }
        normal_edges.insert(id, children);
    }

    NormalGraph {
        root_id,
        names,
        normal_edges,
    }
}

fn normal_dep_closure(features: &str) -> BTreeSet<String> {
    let meta = run_cargo_metadata(features);
    let graph = build_normal_graph(&meta);

    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    visited.insert(graph.root_id.clone());
    queue.push_back(graph.root_id.clone());

    while let Some(curr) = queue.pop_front() {
        if let Some(children) = graph.normal_edges.get(&curr) {
            for child in children {
                if visited.insert(child.clone()) {
                    queue.push_back(child.clone());
                }
            }
        }
    }

    visited
        .into_iter()
        .filter(|id| id != &graph.root_id)
        .filter_map(|id| graph.names.get(&id).cloned())
        .collect()
}

fn collect_manifest_dep_tables(
    manifest: &TomlValue,
    include_patches: bool,
) -> Vec<(String, &toml::map::Map<String, TomlValue>)> {
    let mut tables = Vec::new();
    for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(tbl) = manifest.get(key).and_then(TomlValue::as_table) {
            tables.push((key.to_owned(), tbl));
        }
    }
    if let Some(targets) = manifest.get("target").and_then(TomlValue::as_table) {
        for (cfg, cfg_val) in targets {
            let Some(cfg_tbl) = cfg_val.as_table() else {
                continue;
            };
            for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
                if let Some(tbl) = cfg_tbl.get(key).and_then(TomlValue::as_table) {
                    tables.push((format!("target.{cfg}.{key}"), tbl));
                }
            }
        }
    }
    if include_patches && let Some(patches) = manifest.get("patch").and_then(TomlValue::as_table) {
        for (source, patch_val) in patches {
            if let Some(tbl) = patch_val.as_table() {
                tables.push((format!("patch.{source}"), tbl));
            }
        }
    }
    tables
}

fn assert_no_forbidden_crates(
    feature_label: &str,
    deps: &BTreeSet<String>,
    forbidden_prefixes: &[&str],
    forbidden_exact: &[&str],
) {
    let violations: Vec<&String> = deps
        .iter()
        .filter(|name| {
            forbidden_exact.contains(&name.as_str())
                || forbidden_prefixes.iter().any(|p| name.starts_with(p))
        })
        .collect();
    assert!(
        violations.is_empty(),
        "feature `{feature_label}` pulled forbidden normal dependencies: {violations:?}"
    );
}

// ============================================================================
// 1. Cargo Manifest & Feature Isolation
// ============================================================================

#[test]
fn manifest_single_crate_and_empty_default_features() {
    let manifest = parse_cargo_toml();

    let members = manifest
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(TomlValue::as_array)
        .expect("[workspace].members array in Cargo.toml");
    assert!(
        members.is_empty(),
        "GDS must remain a single-crate workspace with empty [workspace].members, found: {members:?}"
    );

    let default_features = manifest
        .get("features")
        .and_then(|f| f.get("default"))
        .and_then(TomlValue::as_array)
        .expect("[features].default array in Cargo.toml");
    assert!(
        default_features.is_empty(),
        "[features].default must stay empty (`default = []`), found: {default_features:?}"
    );

    let bins = manifest
        .get("bin")
        .and_then(TomlValue::as_array)
        .expect("[[bin]] entries in Cargo.toml");
    let mut bin_names = BTreeSet::new();
    for bin in bins {
        let name = bin
            .get("name")
            .and_then(TomlValue::as_str)
            .expect("[[bin]].name");
        let req = bin
            .get("required-features")
            .and_then(TomlValue::as_array)
            .unwrap_or_else(|| panic!("[[bin]] `{name}` must declare non-empty required-features"));
        assert!(
            !req.is_empty(),
            "[[bin]] `{name}` must declare at least one required-features flag"
        );
        bin_names.insert(name.to_owned());
    }

    for excluded in EXCLUDED_UNMIGRATED_BINS {
        assert!(
            !bin_names.contains(*excluded),
            "unmigrated binary `{excluded}` must not be registered in [[bin]]"
        );
    }
    for active in ACTIVE_BINS {
        assert!(
            bin_names.contains(*active),
            "active binary `{active}` must be registered in [[bin]]"
        );
    }
}

#[test]
fn desktop_protocol_is_pure_serde() {
    let deps = normal_dep_closure("desktop-protocol");
    let allowed: BTreeSet<&str> = [
        "serde",
        "serde_core",
        "serde_derive",
        "proc-macro2",
        "quote",
        "syn",
        "unicode-ident",
    ]
    .into_iter()
    .collect();

    assert!(
        deps.contains("serde"),
        "`desktop-protocol` must include `serde`, got: {deps:?}"
    );
    let unexpected: Vec<&String> = deps
        .iter()
        .filter(|name| !allowed.contains(name.as_str()))
        .collect();
    assert!(
        unexpected.is_empty(),
        "`desktop-protocol` must remain pure Serde; unexpected normal deps: {unexpected:?}"
    );
}

#[test]
fn portal_feature_isolation() {
    let deps = normal_dep_closure("portal");
    assert_no_forbidden_crates(
        "portal",
        &deps,
        &["zgui", "toasty", "russh"],
        &[
            "rusqlite",
            "alacritty_terminal",
            "portable-pty",
            "smb",
            "async-io",
            "async-process",
            "async-signal",
        ],
    );
}

#[test]
fn service_feature_isolation() {
    let tm_deps = normal_dep_closure("task-manager");
    assert_no_forbidden_crates(
        "task-manager",
        &tm_deps,
        &["zgui", "zbus", "toasty"],
        &["ashpd", "rusqlite"],
    );

    let img_deps = normal_dep_closure("image-engine");
    assert_no_forbidden_crates(
        "image-engine",
        &img_deps,
        &["zgui", "zbus", "toasty"],
        &["ashpd", "rusqlite"],
    );

    let app_deps = normal_dep_closure("app");
    assert_no_forbidden_crates("app", &app_deps, &["zgui-ui", "toasty"], &["rusqlite"]);
}

#[test]
fn no_first_party_async_io_and_tokio_dbus_deps() {
    let manifest = parse_cargo_toml();
    let forbidden_direct = ["async-io", "async-process", "async-signal"];
    let tokio_dbus_crates = ["zbus", "ashpd", "oo7"];

    for (section, table) in collect_manifest_dep_tables(&manifest, false) {
        for (dep_key, spec) in table {
            let pkg_name = spec
                .as_table()
                .and_then(|t| t.get("package"))
                .and_then(TomlValue::as_str)
                .unwrap_or(dep_key.as_str());

            assert!(
                !forbidden_direct.contains(&pkg_name),
                "Cargo.toml [{section}] must not depend directly on `{pkg_name}`"
            );

            if tokio_dbus_crates.contains(&pkg_name) {
                let dep_tbl = spec.as_table().unwrap_or_else(|| {
                    panic!(
                        "Cargo.toml [{section}].{dep_key} must use an inline table disabling default features"
                    )
                });
                let default_features = dep_tbl
                    .get("default-features")
                    .and_then(TomlValue::as_bool)
                    .unwrap_or(true);
                assert!(
                    !default_features,
                    "Cargo.toml [{section}].{dep_key} must set `default-features = false`"
                );
                let has_tokio = dep_tbl
                    .get("features")
                    .and_then(TomlValue::as_array)
                    .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("tokio")));
                assert!(
                    has_tokio,
                    "Cargo.toml [{section}].{dep_key} must explicitly enable the `tokio` feature"
                );
            }
        }
    }

    // 1. Verify all non-zgui backend/D-Bus/portal/remote/storage/plugin/image-engine features
    // pull zero async-io runtime crates transitively.
    let non_zgui_deps = normal_dep_closure(
        "desktop,remote,portal,storage,context-actions,plugins-js,file-inspection,image-engine",
    );
    assert_no_forbidden_crates(
        "desktop,remote,portal,storage,context-actions,plugins-js,file-inspection,image-engine",
        &non_zgui_deps,
        &[],
        &forbidden_direct,
    );

    // 2. In the full GUI feature graph, verify `gds` never directly pulls async-io crates,
    // no non-async-* crate has a mandatory normal dep on them, and only the known Wayland/AT-SPI
    // upstream boundary (`zgui-platform-wayland` / `accesskit_unix`) enables `zbus` default features.
    let meta = run_cargo_metadata("files,images,mail,portal,calendar");
    let graph = build_normal_graph(&meta);

    if let Some(root_children) = graph.normal_edges.get(&graph.root_id) {
        for child_id in root_children {
            let name = graph.names.get(child_id).map_or("", String::as_str);
            assert!(
                !forbidden_direct.contains(&name),
                "`gds` must never directly pull `{name}`"
            );
        }
    }

    let mut normal_closure_ids = BTreeSet::new();
    let mut queue = VecDeque::new();
    normal_closure_ids.insert(graph.root_id.clone());
    queue.push_back(graph.root_id.clone());
    while let Some(curr) = queue.pop_front() {
        if let Some(children) = graph.normal_edges.get(&curr) {
            for child in children {
                if normal_closure_ids.insert(child.clone()) {
                    queue.push_back(child.clone());
                }
            }
        }
    }

    let allowed_zbus_default_parents = ["zgui-platform-wayland", "accesskit_unix"];
    let mut bad_edges = Vec::new();
    for pkg in meta["packages"]
        .as_array()
        .expect("metadata.packages array")
    {
        let pkg_id = pkg["id"].as_str().expect("package id");
        if !normal_closure_ids.contains(pkg_id) {
            continue;
        }
        let pkg_name = pkg["name"].as_str().expect("package name");
        for dep in pkg["dependencies"]
            .as_array()
            .expect("package.dependencies array")
        {
            if !dep["kind"].is_null() {
                continue;
            }
            let dep_name = dep["name"].as_str().expect("dep name");
            let optional = dep["optional"].as_bool().unwrap_or(false);
            let uses_default = dep["uses_default_features"].as_bool().unwrap_or(true);

            if forbidden_direct.contains(&dep_name)
                && !optional
                && !forbidden_direct.contains(&pkg_name)
            {
                bad_edges.push(format!("{pkg_name} -> {dep_name} (mandatory normal dep)"));
            }
            if dep_name == "zbus"
                && uses_default
                && !allowed_zbus_default_parents.contains(&pkg_name)
            {
                bad_edges.push(format!("{pkg_name} -> zbus (uses_default_features = true)"));
            }
        }
    }
    assert!(
        bad_edges.is_empty(),
        "unexpected crates pull async-io or default-feature zbus in files,images,mail,portal,calendar:\n{}",
        bad_edges.join("\n")
    );
}

#[test]
fn no_vendor_and_pinned_gandesktop_git_forks() {
    let root = repo_root();
    assert!(
        !root.join("vendor").exists(),
        "third-party crates must never be vendored into `vendor/`"
    );

    let manifest = parse_cargo_toml();
    let mut fork_repos = BTreeSet::new();

    for (section, table) in collect_manifest_dep_tables(&manifest, true) {
        for (dep_key, spec) in table {
            let Some(dep_tbl) = spec.as_table() else {
                continue;
            };
            let Some(git_url) = dep_tbl.get("git").and_then(TomlValue::as_str) else {
                continue;
            };
            let repo_slug = git_url
                .strip_prefix("https://github.com/GanDesktop/")
                .unwrap_or_else(|| {
                    panic!(
                        "Cargo.toml [{section}].{dep_key} git URL `{git_url}` must point under https://github.com/GanDesktop/"
                    )
                });
            let repo_name = repo_slug
                .trim_end_matches('/')
                .trim_end_matches(".git")
                .split('/')
                .next()
                .expect("fork repo name");
            assert!(
                dep_tbl.get("branch").and_then(TomlValue::as_str).is_some()
                    || dep_tbl.get("rev").and_then(TomlValue::as_str).is_some(),
                "Cargo.toml [{section}].{dep_key} git dependency `{git_url}` must pin `branch` or `rev`"
            );
            fork_repos.insert(repo_name.to_owned());
        }
    }

    // Verify `[patch.crates-io]` strictly against the explicit in-code allowlist.
    let patch_table = manifest
        .get("patch")
        .and_then(|p| p.get("crates-io"))
        .and_then(TomlValue::as_table)
        .expect("[patch.crates-io] table in Cargo.toml");
    let actual_patches: BTreeSet<String> = patch_table.keys().cloned().collect();
    let allowed_patches: BTreeSet<String> = ALLOWED_CRATES_IO_PATCHES
        .iter()
        .map(|(name, _)| (*name).to_owned())
        .collect();
    assert_eq!(
        actual_patches, allowed_patches,
        "[patch.crates-io] entries drifted from ALLOWED_CRATES_IO_PATCHES"
    );

    // When `docs/decisions/upstream-patches.md` exists on disk, also verify every patched crate
    // (or its GanDesktop/<repo> fork) is documented there.
    let upstream_doc_path = root.join("docs/decisions/upstream-patches.md");
    if upstream_doc_path.is_file() {
        let doc = read_text(&upstream_doc_path);
        for (crate_name, spec) in patch_table {
            let fork_slug = spec
                .as_table()
                .and_then(|t| t.get("git"))
                .and_then(TomlValue::as_str)
                .and_then(|u| u.strip_prefix("https://github.com/"))
                .map(|s| s.trim_end_matches('/').trim_end_matches(".git"));
            let documented =
                doc.contains(crate_name) || fork_slug.is_some_and(|slug| doc.contains(slug));
            assert!(
                documented,
                "[patch.crates-io] `{crate_name}` (fork `{fork_slug:?}`) is not documented in docs/decisions/upstream-patches.md"
            );
        }
    }

    // Verify `packaging/nix/cargo-lock.nix` covers every GanDesktop/<repo> fork.
    let cargo_lock_nix = read_text(&root.join("packaging/nix/cargo-lock.nix"));
    let expected_hash_prefix = |repo: &str| match repo {
        "bas" => "outputHashes.\"bas-client-",
        "blitz" => "outputHashes.\"blitz-dom-",
        "notify" => "outputHashes.\"notify-",
        "rustix" => "outputHashes.\"rustix-",
        "zgui" => "outputHashes.\"zgui-",
        other => panic!("unmapped GanDesktop fork `{other}`; add its cargo-lock.nix check"),
    };
    for repo in &fork_repos {
        let prefix = expected_hash_prefix(repo);
        assert!(
            cargo_lock_nix.contains(prefix),
            "packaging/nix/cargo-lock.nix is missing an `{prefix}...` entry for GanDesktop/{repo}"
        );
    }
}

// ============================================================================
// Rust Source Parsing Helpers (Comment/String Stripping & Path Extraction)
// ============================================================================

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Strips Rust line comments, nested block comments, normal/byte/raw string literals, and
/// char/byte-char literals while preserving exact `\n` line counts.
fn strip_rust_comments_and_strings(src: &str) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        // Line comment `// ...`
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            out.push_str("  ");
            i += 2;
            while i < len && bytes[i] != b'\n' {
                out.push(' ');
                i += 1;
            }
            continue;
        }

        // Nested block comment `/* ... */`
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let mut depth = 1usize;
            out.push_str("  ");
            i += 2;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    out.push_str("  ");
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    out.push_str("  ");
                    i += 2;
                } else if bytes[i] == b'\n' {
                    out.push('\n');
                    i += 1;
                } else {
                    out.push(' ');
                    i += 1;
                }
            }
            continue;
        }

        // Raw string literals: `r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`
        if let Some((prefix_len, hashes)) = match_raw_string_start(bytes, i) {
            for _ in 0..prefix_len {
                out.push(' ');
            }
            i += prefix_len;
            out.push('"');
            while i < len {
                if bytes[i] == b'"' {
                    let mut h = 0;
                    while h < hashes && i + 1 + h < len && bytes[i + 1 + h] == b'#' {
                        h += 1;
                    }
                    if h == hashes {
                        out.push('"');
                        for _ in 0..hashes {
                            out.push(' ');
                        }
                        i += 1 + hashes;
                        break;
                    }
                }
                if bytes[i] == b'\n' {
                    out.push('\n');
                } else {
                    out.push(' ');
                }
                i += 1;
            }
            continue;
        }

        // Byte or C normal string literals: `b"..."`, `c"..."`
        if (bytes[i] == b'b' || bytes[i] == b'c')
            && i + 1 < len
            && bytes[i + 1] == b'"'
            && (i == 0 || !is_ident_continue(bytes[i - 1]))
        {
            out.push(' ');
            i += 1;
            // Fall through to normal string handling below on next iteration
            continue;
        }

        // Normal string literal `"..."`
        if bytes[i] == b'"' {
            out.push('"');
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    out.push(' ');
                    if bytes[i + 1] == b'\n' {
                        out.push('\n');
                    } else {
                        out.push(' ');
                    }
                    i += 2;
                } else if bytes[i] == b'"' {
                    out.push('"');
                    i += 1;
                    break;
                } else if bytes[i] == b'\n' {
                    out.push('\n');
                    i += 1;
                } else {
                    out.push(' ');
                    i += 1;
                }
            }
            continue;
        }

        // Byte-char literal `b'x'`
        if bytes[i] == b'b'
            && i + 1 < len
            && bytes[i + 1] == b'\''
            && (i == 0 || !is_ident_continue(bytes[i - 1]))
            && let Some(char_len) = match_char_literal(src, i + 1)
        {
            out.push_str(" ''");
            for _ in 0..(char_len.saturating_sub(2)) {
                out.push(' ');
            }
            i += 1 + char_len;
            continue;
        }

        // Char literal `'x'`, `'\''`, `'"'`, `'\u{...}'` (never match lifetimes `'a`)
        if bytes[i] == b'\''
            && let Some(char_len) = match_char_literal(src, i)
        {
            out.push_str("''");
            for _ in 0..(char_len.saturating_sub(2)) {
                out.push(' ');
            }
            i += char_len;
            continue;
        }

        let ch = src[i..].chars().next().expect("valid UTF-8 char");
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn match_raw_string_start(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    if i > 0 && is_ident_continue(bytes[i - 1]) {
        return None;
    }
    let len = bytes.len();
    let r_pos = if bytes[i] == b'r' {
        i
    } else if (bytes[i] == b'b' || bytes[i] == b'c') && i + 1 < len && bytes[i + 1] == b'r' {
        i + 1
    } else {
        return None;
    };
    let mut p = r_pos + 1;
    let mut hashes = 0usize;
    while p < len && bytes[p] == b'#' {
        hashes += 1;
        p += 1;
    }
    if p < len && bytes[p] == b'"' {
        Some(((p + 1) - i, hashes))
    } else {
        None
    }
}

fn match_char_literal(src: &str, quote_pos: usize) -> Option<usize> {
    let rest = &src[quote_pos + 1..];
    let mut chars = rest.chars();
    let first = chars.next()?;
    if first == '\'' || first == '\n' || first == '\r' {
        return None;
    }
    if first == '\\' {
        // Escaped char literal: find closing `'` on same line within 12 chars
        let mut offset = 1; // past '\\'
        let escaped = chars.next()?;
        if escaped == '\n' || escaped == '\r' {
            return None;
        }
        offset += escaped.len_utf8();
        for ch in chars {
            if ch == '\'' {
                return Some(1 + offset + 1);
            }
            if ch == '\n' || ch == '\r' || offset > 12 {
                return None;
            }
            offset += ch.len_utf8();
        }
        None
    } else if chars.next() == Some('\'') {
        Some(1 + first.len_utf8() + 1)
    } else {
        None
    }
}

fn line_at_offset(src: &str, byte_offset: usize) -> usize {
    src[..byte_offset].bytes().filter(|&b| b == b'\n').count() + 1
}

#[derive(Debug, Clone)]
enum UseTok {
    Ident(String, usize),
    ColonColon,
    LBrace,
    RBrace,
    Comma,
    Star(usize),
}

fn tokenize_use_clause(clause: &str, base_line: usize) -> Vec<UseTok> {
    let bytes = clause.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut line = base_line;
    let mut toks = Vec::new();
    while i < len {
        match bytes[i] {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b' ' | b'\t' | b'\r' => i += 1,
            b':' if i + 1 < len && bytes[i + 1] == b':' => {
                toks.push(UseTok::ColonColon);
                i += 2;
            }
            b'{' => {
                toks.push(UseTok::LBrace);
                i += 1;
            }
            b'}' => {
                toks.push(UseTok::RBrace);
                i += 1;
            }
            b',' => {
                toks.push(UseTok::Comma);
                i += 1;
            }
            b'*' => {
                toks.push(UseTok::Star(line));
                i += 1;
            }
            b if is_ident_start(b) => {
                let start = i;
                while i < len && is_ident_continue(bytes[i]) {
                    i += 1;
                }
                let ident = &clause[start..i];
                if ident == "as" {
                    // Skip alias identifier
                    while i < len && bytes[i].is_ascii_whitespace() {
                        if bytes[i] == b'\n' {
                            line += 1;
                        }
                        i += 1;
                    }
                    while i < len && is_ident_continue(bytes[i]) {
                        i += 1;
                    }
                } else {
                    toks.push(UseTok::Ident(ident.to_owned(), line));
                }
            }
            _ => i += 1,
        }
    }
    toks
}

fn expand_use_tree(
    toks: &[UseTok],
    pos: &mut usize,
    prefix: &[String],
    out: &mut Vec<(usize, String)>,
) {
    let mut segs: Vec<String> = prefix.to_vec();
    let mut last_line = 0usize;

    while *pos < toks.len() {
        match &toks[*pos] {
            UseTok::ColonColon => {
                *pos += 1;
            }
            UseTok::Ident(id, ln) => {
                last_line = *ln;
                if id != "self" {
                    segs.push(id.clone());
                }
                *pos += 1;
            }
            UseTok::Star(ln) => {
                last_line = *ln;
                segs.push("*".to_owned());
                *pos += 1;
                break;
            }
            UseTok::LBrace => {
                *pos += 1;
                while *pos < toks.len() {
                    if matches!(toks[*pos], UseTok::RBrace) {
                        *pos += 1;
                        break;
                    }
                    if matches!(toks[*pos], UseTok::Comma) {
                        *pos += 1;
                        continue;
                    }
                    expand_use_tree(toks, pos, &segs, out);
                    if *pos < toks.len() && matches!(toks[*pos], UseTok::Comma) {
                        *pos += 1;
                    }
                }
                return;
            }
            UseTok::Comma | UseTok::RBrace => break,
        }
    }

    if !segs.is_empty() {
        out.push((last_line, segs.join("::")));
    }
}

/// Extracts all fully expanded `use ...;` paths and inline `crate::...` / `gds::...` / `super::...`
/// paths from comment-and-string-stripped Rust source.
fn extract_rust_paths(cleaned: &str) -> Vec<(usize, String)> {
    let bytes = cleaned.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut i = 0;

    while i < len {
        // Skip visibility restrictions like `pub(in crate::foo::bar)` so they are not counted
        // as imports of another module.
        if bytes[i..].starts_with(b"pub")
            && (i == 0 || !is_ident_continue(bytes[i - 1]))
            && i + 3 < len
            && !is_ident_continue(bytes[i + 3])
        {
            let mut j = i + 3;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < len && bytes[j] == b'(' {
                let mut depth = 1usize;
                j += 1;
                while j < len && depth > 0 {
                    if bytes[j] == b'(' {
                        depth += 1;
                    } else if bytes[j] == b')' {
                        depth -= 1;
                    }
                    j += 1;
                }
                i = j;
                continue;
            }
        }

        // `use <tree>;` statement
        if bytes[i..].starts_with(b"use")
            && (i == 0 || !is_ident_continue(bytes[i - 1]))
            && i + 3 < len
            && bytes[i + 3].is_ascii_whitespace()
        {
            let start = i + 3;
            if let Some(rel_semi) = cleaned[start..].find(';') {
                let clause = &cleaned[start..start + rel_semi];
                let base_line = line_at_offset(cleaned, start);
                let toks = tokenize_use_clause(clause, base_line);
                let mut pos = 0;
                expand_use_tree(&toks, &mut pos, &[], &mut out);
                i = start + rel_semi + 1;
                continue;
            }
        }

        // Inline path starting with `crate::`, `gds::`, or `super::`
        if is_ident_start(bytes[i]) && (i == 0 || !is_ident_continue(bytes[i - 1])) {
            let start = i;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            let head = &cleaned[start..i];
            if matches!(head, "crate" | "gds" | "super")
                && i + 1 < len
                && bytes[i] == b':'
                && bytes[i + 1] == b':'
            {
                let mut path = head.to_owned();
                while i + 1 < len && bytes[i] == b':' && bytes[i + 1] == b':' {
                    let save = i;
                    i += 2;
                    if i < len && is_ident_start(bytes[i]) {
                        let seg_start = i;
                        while i < len && is_ident_continue(bytes[i]) {
                            i += 1;
                        }
                        path.push_str("::");
                        path.push_str(&cleaned[seg_start..i]);
                    } else {
                        i = save;
                        break;
                    }
                }
                out.push((line_at_offset(cleaned, start), path));
            }
            continue;
        }

        i += 1;
    }

    out
}

fn contains_word_token(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let left_ok = abs == 0 || !is_ident_continue(h[abs - 1]);
        let right = abs + n.len();
        let right_ok = right >= h.len() || !is_ident_continue(h[right]);
        if left_ok && right_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

fn find_balanced_paren_body(src: &str, open_paren_pos: usize) -> Option<(usize, usize)> {
    let bytes = src.as_bytes();
    if bytes.get(open_paren_pos) != Some(&b'(') {
        return None;
    }
    let mut depth = 0usize;
    let mut i = open_paren_pos;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((open_paren_pos + 1, i));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

// ============================================================================
// 2. Source Architecture & FSD Layering
// ============================================================================

fn assert_dir_never_imports_ui_or_zgui(dir: &Path, label: &str) {
    let files = collect_files_with_ext(dir, "rs");
    assert!(!files.is_empty(), "expected Rust files under {label}");

    let mut violations = Vec::new();
    for path in files {
        let raw = read_text(&path);
        let cleaned = strip_rust_comments_and_strings(&raw);

        for (line, import_path) in extract_rust_paths(&cleaned) {
            let segs: Vec<&str> = import_path.split("::").collect();
            if import_path == "crate::ui"
                || import_path.starts_with("crate::ui::")
                || import_path == "gds::ui"
                || import_path.starts_with("gds::ui::")
                || segs.iter().any(|s| s.starts_with("zgui"))
            {
                violations.push(format!("{}:{line}: `{import_path}`", rel_display(&path)));
            }
        }

        // Also scan bare identifiers starting with `zgui` (e.g. `zgui::...` or `zgui_image::...`)
        let bytes = cleaned.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if is_ident_start(bytes[i]) {
                let start = i;
                while i < bytes.len() && is_ident_continue(bytes[i]) {
                    i += 1;
                }
                let ident = &cleaned[start..i];
                if ident == "zgui" || ident.starts_with("zgui_") {
                    violations.push(format!(
                        "{}:{}: identifier `{ident}`",
                        rel_display(&path),
                        line_at_offset(&cleaned, start)
                    ));
                }
            } else {
                i += 1;
            }
        }
    }

    assert!(
        violations.is_empty(),
        "{label} must never import crate::ui, gds::ui, or zgui*:\n{}",
        violations.join("\n")
    );
}

#[test]
fn service_never_imports_ui_or_zgui() {
    assert_dir_never_imports_ui_or_zgui(&repo_root().join("src/service"), "src/service/**");
}

#[test]
fn calendar_entities_never_import_ui_or_zgui() {
    assert_dir_never_imports_ui_or_zgui(
        &repo_root().join("bin/calendar/src/entities"),
        "bin/calendar/src/entities/**",
    );
}

fn shared_ui_layer_of_export(symbol: &str) -> Option<&'static str> {
    match symbol {
        "primitives"
        | "avatar"
        | "badge"
        | "capacity"
        | "card"
        | "empty"
        | "icon"
        | "kbd"
        | "link"
        | "separator"
        | "spinner"
        | "styles"
        | "themed_icon"
        | "tooltip"
        | "metadata"
        | "Avatar"
        | "AvatarBadge"
        | "AvatarBadgeProps"
        | "AvatarGroup"
        | "AvatarGroupCount"
        | "AvatarGroupCountProps"
        | "AvatarGroupProps"
        | "AvatarProps"
        | "AvatarSize"
        | "initials_for_name"
        | "Badge"
        | "BadgeProps"
        | "BadgeVariant"
        | "Card"
        | "CardAction"
        | "CardActionProps"
        | "CardContent"
        | "CardContentProps"
        | "CardDescription"
        | "CardDescriptionProps"
        | "CardFooter"
        | "CardFooterProps"
        | "CardHeader"
        | "CardHeaderProps"
        | "CardProps"
        | "CardTitle"
        | "CardTitleProps"
        | "GroupBox"
        | "GroupBoxProps"
        | "Tag"
        | "TagProps"
        | "TagSize"
        | "TagTone"
        | "EmptyState"
        | "EmptyStateProps"
        | "Kbd"
        | "KbdGroup"
        | "KbdGroupProps"
        | "KbdProps"
        | "Link"
        | "LinkProps"
        | "LinkTone"
        | "Separator"
        | "SeparatorOrientation"
        | "SeparatorProps"
        | "progress"
        | "Progress"
        | "ProgressProps"
        | "ProgressSize"
        | "ProgressTone"
        | "RingProgress"
        | "RingProgressProps"
        | "selectable_text"
        | "SelectableText"
        | "SelectableTextProps"
        | "skeleton"
        | "Skeleton"
        | "SkeletonProps"
        | "SkeletonText"
        | "SkeletonTextProps"
        | "SkeletonVariant"
        | "CapacityBar"
        | "CapacityBarProps"
        | "CapacityTone"
        | "Icon"
        | "IconName"
        | "IconProps"
        | "Spinner"
        | "SpinnerProps"
        | "IconCandidates"
        | "IconThemeRegistry"
        | "PathIcon"
        | "PathIconProps"
        | "ThemedIcon"
        | "ThemedIconProps" => Some("primitives"),
        "interaction" | "actions" | "drag" | "keytips" | "region" | "shortcut" | "DragCard"
        | "HeldModifier" | "Shortcut" | "ShortcutBadge" | "ShortcutBadgeProps" | "ShortcutHint"
        | "ShortcutHintProps" => Some("interaction"),
        "controls"
        | "accordion"
        | "button"
        | "clipboard"
        | "description_list"
        | "disclosure"
        | "hover_card"
        | "list"
        | "markdown"
        | "menu"
        | "overflow_toolbar"
        | "popover"
        | "tabs"
        | "time"
        | "tree"
        | "Accordion"
        | "AccordionContent"
        | "AccordionContentProps"
        | "AccordionItem"
        | "AccordionItemProps"
        | "AccordionProps"
        | "AccordionSelection"
        | "AccordionTrigger"
        | "AccordionTriggerProps"
        | "HoverCard"
        | "HoverCardContent"
        | "HoverCardContentProps"
        | "HoverCardProps"
        | "HoverCardTrigger"
        | "HoverCardTriggerProps"
        | "IconButton"
        | "IconButtonProps"
        | "ListSurface"
        | "OverflowAction"
        | "OverflowToolbar"
        | "OverflowToolbarProps"
        | "CopyButton"
        | "CopyButtonProps"
        | "DescriptionLayout"
        | "DescriptionList"
        | "DescriptionListProps"
        | "DescriptionRow"
        | "DescriptionRowProps"
        | "DescriptionSize"
        | "DescriptionValueAlign"
        | "MarkdownView"
        | "MarkdownViewProps"
        | "is_safe_markdown_url"
        | "parse_gfm_blocks"
        | "AnchoredPopover"
        | "AnchoredPopoverProps"
        | "PopoverRect"
        | "RectPopover"
        | "RectPopoverProps"
        | "Tabs"
        | "TabsActivation"
        | "TabsContent"
        | "TabsContentProps"
        | "TabsList"
        | "TabsListProps"
        | "TabsProps"
        | "TabsSize"
        | "TabsTrigger"
        | "TabsTriggerProps"
        | "TabsVariant"
        | "TreeCheckState"
        | "TreeEntry"
        | "TreeItem"
        | "TreeKeyAction"
        | "TreeView"
        | "TreeViewProps"
        | "compute_check_states"
        | "toggle_tree_check"
        | "visible_tree_window" => Some("controls"),
        "layout"
        | "frame"
        | "navigation"
        | "page"
        | "resizable"
        | "sidebar"
        | "split"
        | "window"
        | "Frame"
        | "FrameContext"
        | "FrameFooter"
        | "FrameFooterProps"
        | "FrameProps"
        | "FrameToolbar"
        | "FrameToolbarProps"
        | "FrameWorkspace"
        | "FrameWorkspaceProps"
        | "WindowDragArea"
        | "WindowDragAreaProps"
        | "CornerAction"
        | "CornerActionProps"
        | "CornerButton"
        | "CornerButtonProps"
        | "HoverAction"
        | "HoverActionProps"
        | "NavItem"
        | "NavItemProps"
        | "ContentPage"
        | "ResizableHandle"
        | "ResizableHandleProps"
        | "ResizableOrientation"
        | "ResizablePanel"
        | "ResizablePanelGroup"
        | "ResizablePanelGroupProps"
        | "ResizablePanelProps"
        | "SidebarPresentation"
        | "SidebarState"
        | "use_sidebar_presentation"
        | "use_sidebar_presentation_widths" => Some("layout"),
        "forms"
        | "checkbox"
        | "color_picker"
        | "field"
        | "form_field"
        | "radio"
        | "segmented"
        | "select"
        | "settings"
        | "switch"
        | "toggle_group"
        | "Checkbox"
        | "CheckboxGroup"
        | "CheckboxGroupOption"
        | "CheckboxGroupOrientation"
        | "CheckboxGroupProps"
        | "CheckboxProps"
        | "CheckboxSize"
        | "CheckboxState"
        | "ColorPicker"
        | "ColorPickerProps"
        | "ColorSwatchGroup"
        | "ColorSwatchGroupProps"
        | "ColorSwatchOption"
        | "FormField"
        | "FormFieldOrientation"
        | "FormFieldProps"
        | "RadioGroup"
        | "RadioGroupProps"
        | "RadioOption"
        | "RadioOrientation"
        | "RgbColor"
        | "SegmentedControl"
        | "SegmentedControlProps"
        | "SegmentedOption"
        | "SegmentedSize"
        | "SelectField"
        | "SelectFieldProps"
        | "SelectOption"
        | "ToggleGroup"
        | "ToggleGroupProps"
        | "ToggleGroupSelection"
        | "ToggleOption"
        | "ToggleSwitch"
        | "ToggleSwitchProps"
        | "ToggleSwitchSize" => Some("forms"),
        "feedback"
        | "alert_dialog"
        | "banner"
        | "command_palette"
        | "dialog"
        | "loading_overlay"
        | "notifications"
        | "sheet"
        | "status_popover"
        | "AlertDialog"
        | "AlertDialogProps"
        | "AlertDialogSize"
        | "AlertTone"
        | "BannerTone"
        | "CommandPalette"
        | "CommandPaletteItem"
        | "CommandPaletteProps"
        | "FooterStatusPopover"
        | "FooterStatusPopoverProps"
        | "FooterStatusTone"
        | "InlineBanner"
        | "InlineBannerProps"
        | "LoadingOverlay"
        | "LoadingOverlayProps"
        | "Sheet"
        | "SheetProps"
        | "SheetSide"
        | "SheetSize"
        | "DialogActions" => Some("feedback"),
        "views" | "about" | "file_inspection" | "help" | "logs" | "task_manager" | "terminal"
        | "thumbnail" => Some("views"),
        _ => None,
    }
}

fn shared_ui_layer_rank(layer: &str) -> u8 {
    match layer {
        "primitives" => 0,
        "interaction" => 1,
        "controls" => 2,
        "layout" => 3,
        "forms" => 4,
        "feedback" => 5,
        "views" => 6,
        other => panic!("unknown src/ui layer `{other}`"),
    }
}

#[test]
fn shared_ui_acyclic_layer_dag() {
    let ui_root = repo_root().join("src/ui");
    let files = collect_files_with_ext(&ui_root, "rs");
    assert!(!files.is_empty(), "expected Rust files under src/ui/");

    let mut violations = Vec::new();
    for path in files {
        let rel = path
            .strip_prefix(&ui_root)
            .expect("path inside src/ui")
            .to_string_lossy()
            .replace('\\', "/");

        if rel == "support.rs"
            || path.file_name().and_then(|n| n.to_str()) == Some("tests.rs")
            || rel.split('/').any(|c| c == "tests")
        {
            continue;
        }

        let first = rel.split('/').next().unwrap_or("");
        let src_layer = first.strip_suffix(".rs").unwrap_or(first);
        if shared_ui_layer_of_export(src_layer) != Some(src_layer) {
            continue;
        }
        let src_rank = shared_ui_layer_rank(src_layer);

        let cleaned = strip_rust_comments_and_strings(&read_text(&path));
        for (line, import_path) in extract_rust_paths(&cleaned) {
            let Some(rest) = import_path
                .strip_prefix("crate::ui::")
                .or_else(|| import_path.strip_prefix("gds::ui::"))
            else {
                continue;
            };
            let target_sym = rest.split("::").next().unwrap_or("");
            let Some(tgt_layer) = shared_ui_layer_of_export(target_sym) else {
                continue;
            };
            if tgt_layer != src_layer && shared_ui_layer_rank(tgt_layer) >= src_rank {
                violations.push(format!(
                    "src/ui/{rel}:{line}: layer `{src_layer}` (rank {src_rank}) cannot depend on `{tgt_layer}` (rank {}) via `{import_path}`",
                    shared_ui_layer_rank(tgt_layer)
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "src/ui/** layer DAG violations (primitives <- interaction <- controls <- layout <- forms <- feedback <- views):\n{}",
        violations.join("\n")
    );
}

fn fsd_layer_rank(layer: &str) -> Option<u8> {
    match layer {
        "app" => Some(0),
        "pages" => Some(1),
        "widgets" => Some(2),
        "features" => Some(3),
        "entities" => Some(4),
        "shared" => Some(5),
        _ => None,
    }
}

fn is_fsd_slice_layer(layer: &str) -> bool {
    matches!(layer, "pages" | "widgets" | "features" | "entities")
}

fn check_app_fsd(src_root: &Path) -> BTreeSet<String> {
    let internal_segments = ["api", "model", "impls", "internal", "snapshot"];
    let mut violations = BTreeSet::new();

    for path in collect_files_with_ext(src_root, "rs") {
        let rel = path
            .strip_prefix(src_root)
            .expect("path inside app src")
            .to_string_lossy()
            .replace('\\', "/");
        let components: Vec<&str> = rel.split('/').collect();
        let src_layer_raw = components[0];
        let src_layer = src_layer_raw.strip_suffix(".rs").unwrap_or(src_layer_raw);
        let Some(src_rank) = fsd_layer_rank(src_layer) else {
            continue;
        };

        let src_slice = if is_fsd_slice_layer(src_layer) && components.len() >= 2 {
            Some(components[1].strip_suffix(".rs").unwrap_or(components[1]))
        } else {
            None
        };

        let cleaned = strip_rust_comments_and_strings(&read_text(&path));

        // Rule 4: Forbid `pub mod` / `pub(crate) mod` of internal segments in `<layer>/<slice>.rs`.
        if is_fsd_slice_layer(src_layer) && components.len() == 2 && components[1].ends_with(".rs")
        {
            for (idx, line) in cleaned.lines().enumerate() {
                let trimmed = line.trim_start();
                let after_vis = trimmed
                    .strip_prefix("pub(crate)")
                    .or_else(|| trimmed.strip_prefix("pub"));
                if let Some(rest) = after_vis {
                    let rest = rest.trim_start();
                    if let Some(after_mod) = rest.strip_prefix("mod")
                        && after_mod.chars().next().is_some_and(char::is_whitespace)
                    {
                        let mod_name: String = after_mod
                            .trim_start()
                            .chars()
                            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                            .collect();
                        if internal_segments.contains(&mod_name.as_str()) {
                            violations.insert(format!(
                                "internal-segment-leak: {rel}:{} exposes `mod {mod_name}`",
                                idx + 1
                            ));
                        }
                    }
                }
            }
        }

        // Rules 1, 2, 3, 5 on every `crate::<tgt_layer>::...` path.
        for (_line, import_path) in extract_rust_paths(&cleaned) {
            let Some(rest) = import_path.strip_prefix("crate::") else {
                continue;
            };
            let segs: Vec<&str> = rest.split("::").collect();
            let Some(&tgt_layer) = segs.first() else {
                continue;
            };
            let Some(tgt_rank) = fsd_layer_rank(tgt_layer) else {
                continue;
            };
            let tgt_slice = segs.get(1).copied();

            // Rule 1: Downward layer DAG
            if src_rank > tgt_rank {
                let tgt_label = match tgt_slice {
                    Some(s) if s != "*" => format!("{tgt_layer}/{s}"),
                    _ => tgt_layer.to_owned(),
                };
                violations.insert(format!("layer-inversion: {rel} -> {tgt_label}"));
                continue;
            }

            // Rule 3: `@x` adapter consumer hygiene
            if tgt_layer == "entities" && segs.len() >= 4 && segs[2] == "x" && segs[3] != "*" {
                let consumer = segs[3];
                if src_layer != "entities" || src_slice != Some(consumer) {
                    violations.insert(format!(
                        "invalid-x-consumer: {rel} -> entities::{}::x::{consumer}",
                        segs[1]
                    ));
                }
            }

            // Rule 2: Same-layer peer slice isolation
            if src_layer == tgt_layer
                && is_fsd_slice_layer(src_layer)
                && let (Some(ss), Some(ts)) = (src_slice, tgt_slice)
                && ts != "*"
                && ss != ts
            {
                let allowed_x =
                    src_layer == "entities" && segs.len() >= 4 && segs[2] == "x" && segs[3] == ss;
                if !allowed_x {
                    violations.insert(format!("peer-slice: {src_layer}/{ss} -> {tgt_layer}/{ts}"));
                }
            }

            // Rule 5: No deep cross-slice submodule traversal
            if is_fsd_slice_layer(tgt_layer)
                && segs.len() >= 4
                && segs[2] != "x"
                && let Some(ts) = tgt_slice
                && (src_layer != tgt_layer || src_slice != Some(ts))
            {
                let sub1 = segs[2];
                let sub2 = segs[3];
                if sub1 != "*" && sub2 != "*" {
                    let sub_dir = src_root.join(tgt_layer).join(ts).join(sub1);
                    if sub_dir.join(format!("{sub2}.rs")).is_file() || sub_dir.join(sub2).is_dir() {
                        violations.insert(format!(
                            "deep-cross-slice: {rel} -> {tgt_layer}::{ts}::{sub1}::{sub2}"
                        ));
                    }
                }
            }
        }
    }

    violations
}

#[test]
fn fsd_layer_dag_and_slice_encapsulation() {
    let root = repo_root();

    for (label, src_dir) in [
        ("bin/files", root.join("bin/files/src")),
        ("bin/images", root.join("bin/images/src")),
        ("bin/calendar", root.join("bin/calendar/src")),
    ] {
        let violations = check_app_fsd(&src_dir);
        assert!(
            violations.is_empty(),
            "{label} FSD violations (0 exceptions permitted):\n{}",
            violations.into_iter().collect::<Vec<_>>().join("\n")
        );
    }

    let mail_actual = check_app_fsd(&root.join("bin/mail/src"));
    let mail_expected: BTreeSet<String> = MAIL_FSD_DEBT.iter().map(|s| (*s).to_owned()).collect();
    if mail_actual != mail_expected {
        let new_violations: Vec<&String> = mail_actual.difference(&mail_expected).collect();
        let retired_debt: Vec<&String> = mail_expected.difference(&mail_actual).collect();
        panic!(
            "bin/mail FSD debt ratchet mismatch!\n  New violations (fix these): {new_violations:#?}\n  Retired debt (remove from MAIL_FSD_DEBT): {retired_debt:#?}"
        );
    }
}

#[test]
fn files_volumes_decoupled_from_places_and_preferences() {
    let root = repo_root();
    let api_dir = root.join("bin/files/src/entities/location/api");
    let mut files = vec![api_dir.join("volumes.rs")];
    files.extend(collect_files_with_ext(&api_dir.join("volumes"), "rs"));

    let mut violations = Vec::new();
    for path in files {
        let cleaned = strip_rust_comments_and_strings(&read_text(&path));
        for (line, import_path) in extract_rust_paths(&cleaned) {
            let segs: Vec<&str> = import_path.split("::").collect();
            if segs.iter().any(|s| matches!(*s, "places" | "preferences")) {
                violations.push(format!("{}:{line}: `{import_path}`", rel_display(&path)));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "live volume discovery (`volumes.rs` / `volumes/**`) must stay decoupled from saved places and preferences:\n{}",
        violations.join("\n")
    );
}

// ============================================================================
// 3. zgui Reactive Safety & Environment Hygiene
// ============================================================================

fn active_ui_rust_files() -> Vec<PathBuf> {
    let root = repo_root();
    let mut files = collect_files_with_ext(&root.join("src"), "rs");
    for app in ACTIVE_GUI_APPS {
        files.extend(collect_files_with_ext(
            &root.join("bin").join(app).join("src"),
            "rs",
        ));
    }
    files
}

#[test]
fn zgui_on_cleanup_local_forbids_context_lookup() {
    let forbidden = [
        "use_local_context",
        "try_use_local_context",
        "use_context",
        "try_use_context",
        "Gds::current",
        "Gds::try_current",
    ];
    let mut violations = Vec::new();

    for path in active_ui_rust_files() {
        let cleaned = strip_rust_comments_and_strings(&read_text(&path));
        let mut cursor = 0;
        while let Some(pos) = cleaned[cursor..].find("on_cleanup_local") {
            let abs = cursor + pos;
            let left_ok = abs == 0 || !is_ident_continue(cleaned.as_bytes()[abs - 1]);
            let after = abs + "on_cleanup_local".len();
            if left_ok {
                let mut open = after;
                while open < cleaned.len() && cleaned.as_bytes()[open].is_ascii_whitespace() {
                    open += 1;
                }
                if cleaned.as_bytes().get(open) == Some(&b'(')
                    && let Some((body_start, body_end)) = find_balanced_paren_body(&cleaned, open)
                {
                    let body = &cleaned[body_start..body_end];
                    for sym in forbidden {
                        if contains_word_token(body, sym) {
                            violations.push(format!(
                                "{}:{}: `on_cleanup_local` calls forbidden context lookup `{sym}`",
                                rel_display(&path),
                                line_at_offset(&cleaned, abs)
                            ));
                        }
                    }
                }
            }
            cursor = after;
        }
    }

    assert!(
        violations.is_empty(),
        "context lookups inside `on_cleanup_local` fail after owner teardown:\n{}",
        violations.join("\n")
    );
}

#[derive(Clone, Debug)]
struct FnScope {
    name: String,
    returns_view: bool,
    is_component: bool,
}

#[test]
fn zgui_provide_context_requires_component_or_scoped() {
    let mut violations = Vec::new();

    for path in active_ui_rust_files() {
        let cleaned = strip_rust_comments_and_strings(&read_text(&path));
        let bytes = cleaned.as_bytes();
        let len = bytes.len();

        let mut brace_stack: Vec<Option<FnScope>> = Vec::new();
        let mut paren_stack: Vec<bool> = Vec::new(); // true if this `(` belongs to `Scoped::new(`
        let mut pending_component = false;
        let mut i = 0;

        while i < len {
            // Track attributes `#[...]` preceding an item
            if bytes[i] == b'#' && i + 1 < len && bytes[i + 1] == b'[' {
                let start = i;
                let mut depth = 0usize;
                i += 1;
                while i < len {
                    if bytes[i] == b'[' {
                        depth += 1;
                    } else if bytes[i] == b']' {
                        depth -= 1;
                        if depth == 0 {
                            let attr = &cleaned[start..=i];
                            if contains_word_token(attr, "component") {
                                pending_component = true;
                            }
                            i += 1;
                            break;
                        }
                    }
                    i += 1;
                }
                continue;
            }

            // Detect `fn <name>(...) -> <ret> {`
            if bytes[i..].starts_with(b"fn")
                && (i == 0 || !is_ident_continue(bytes[i - 1]))
                && i + 2 < len
                && bytes[i + 2].is_ascii_whitespace()
            {
                let mut j = i + 2;
                while j < len && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let name_start = j;
                while j < len && is_ident_continue(bytes[j]) {
                    j += 1;
                }
                let fn_name = cleaned[name_start..j].to_owned();
                if !fn_name.is_empty() {
                    // Advance past optional generics `<...>` and parameter list `(...)`
                    let mut angle = 0usize;
                    let mut paren = 0usize;
                    let mut saw_params = false;
                    let mut ret_start = None;
                    let mut body_brace = None;
                    while j < len {
                        match bytes[j] {
                            b'<' if paren == 0 && ret_start.is_none() => angle += 1,
                            b'>' if paren == 0 && ret_start.is_none() && angle > 0 => angle -= 1,
                            b'(' if angle == 0 => {
                                paren += 1;
                                saw_params = true;
                            }
                            b')' if angle == 0 && paren > 0 => paren -= 1,
                            b'-' if angle == 0
                                && paren == 0
                                && saw_params
                                && j + 1 < len
                                && bytes[j + 1] == b'>'
                                && ret_start.is_none() =>
                            {
                                ret_start = Some(j + 2);
                                j += 1;
                            }
                            b'{' if angle == 0 && paren == 0 && saw_params => {
                                body_brace = Some(j);
                                break;
                            }
                            b';' if angle == 0 && paren == 0 => break,
                            _ => {}
                        }
                        j += 1;
                    }

                    if let Some(brace_pos) = body_brace {
                        let returns_view = ret_start.is_some_and(|rs| {
                            let ret_slice = &cleaned[rs..brace_pos];
                            contains_word_token(ret_slice, "AnyView")
                                || contains_word_token(ret_slice, "IntoView")
                        });
                        let scope = FnScope {
                            name: fn_name,
                            returns_view,
                            is_component: pending_component,
                        };
                        pending_component = false;
                        brace_stack.push(Some(scope));
                        i = brace_pos + 1;
                        continue;
                    }
                    pending_component = false;
                }
            }

            // Track `Scoped::new(` calls on the paren stack
            if bytes[i..].starts_with(b"Scoped::new")
                && (i == 0 || !is_ident_continue(bytes[i - 1]))
            {
                let mut j = i + "Scoped::new".len();
                while j < len && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if bytes.get(j) == Some(&b'(') {
                    paren_stack.push(true);
                    i = j + 1;
                    continue;
                }
            }

            // Check `provide_local_context(` and `.provide(`
            let matched_provide = if bytes[i..].starts_with(b"provide_local_context")
                && (i == 0 || !is_ident_continue(bytes[i - 1]))
            {
                let mut j = i + "provide_local_context".len();
                while j < len && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                (bytes.get(j) == Some(&b'(')).then_some(("provide_local_context", j))
            } else if bytes[i] == b'.' {
                let mut j = i + 1;
                while j < len && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if bytes[j..].starts_with(b"provide") {
                    let after = j + "provide".len();
                    let mut k = after;
                    while k < len && bytes[k].is_ascii_whitespace() {
                        k += 1;
                    }
                    (bytes.get(k) == Some(&b'(')).then_some((".provide", k))
                } else {
                    None
                }
            } else {
                None
            };

            if let Some((call_kind, _)) = matched_provide
                && let Some(enclosing) = brace_stack.iter().rev().flatten().next()
                && enclosing.returns_view
                && !enclosing.is_component
            {
                let inside_scoped = paren_stack.iter().any(|&is_scoped| is_scoped);
                if !inside_scoped {
                    violations.push(format!(
                        "{}:{}: `{}` in plain view function `{}` must run inside `#[component]` or `Scoped::new(...)`",
                        rel_display(&path),
                        line_at_offset(&cleaned, i),
                        call_kind,
                        enclosing.name
                    ));
                }
            }

            match bytes[i] {
                b'{' => {
                    pending_component = false;
                    brace_stack.push(None);
                }
                b'}' => {
                    pending_component = false;
                    brace_stack.pop();
                }
                b';' => {
                    pending_component = false;
                }
                b'(' => paren_stack.push(false),
                b')' => {
                    paren_stack.pop();
                }
                _ => {}
            }
            i += 1;
        }
    }

    assert!(
        violations.is_empty(),
        "zgui context provision outside #[component] / Scoped::new leaks across sibling views:\n{}",
        violations.join("\n")
    );
}

#[test]
fn no_raw_dialog_content_or_menu_context_outside_shared_ui() {
    let root = repo_root();
    let ui_dir = root.join("src/ui");
    let mut files: Vec<PathBuf> = collect_files_with_ext(&root.join("src"), "rs")
        .into_iter()
        .filter(|p| !p.starts_with(&ui_dir))
        .collect();
    for app in ["files", "images", "mail", "portal", "calendar"] {
        files.extend(collect_files_with_ext(
            &root.join("bin").join(app).join("src"),
            "rs",
        ));
    }

    let mut violations = Vec::new();
    for path in files {
        let cleaned = strip_rust_comments_and_strings(&read_text(&path));
        for forbidden in ["DialogContent", "MenuContext"] {
            if contains_word_token(&cleaned, forbidden) {
                violations.push(format!(
                    "{}: uses raw `{forbidden}` outside `src/ui/**`",
                    rel_display(&path)
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "apps and non-UI modules must mount dialogs/menus via `gds::ui`, never raw `DialogContent`/`MenuContext`:\n{}",
        violations.join("\n")
    );
}

#[test]
fn no_env_mutation_in_rust_sources_or_tests() {
    let root = repo_root();
    let mut files = collect_files_with_ext(&root.join("src"), "rs");
    for app in ["files", "images", "mail", "portal", "calendar"] {
        files.extend(collect_files_with_ext(
            &root.join("bin").join(app).join("src"),
            "rs",
        ));
    }
    files.extend(collect_files_with_ext(&root.join("tests"), "rs"));
    let build_rs = root.join("build.rs");
    if build_rs.is_file() {
        files.push(build_rs);
    }

    let mut violations = Vec::new();
    for path in files {
        let cleaned = strip_rust_comments_and_strings(&read_text(&path));
        for forbidden in ["set_var", "remove_var"] {
            let mut cursor = 0;
            while let Some(pos) = cleaned[cursor..].find(forbidden) {
                let abs = cursor + pos;
                let left_ok = abs == 0 || !is_ident_continue(cleaned.as_bytes()[abs - 1]);
                let after = abs + forbidden.len();
                let mut j = after;
                while j < cleaned.len() && cleaned.as_bytes()[j].is_ascii_whitespace() {
                    j += 1;
                }
                if left_ok && cleaned.as_bytes().get(j) == Some(&b'(') {
                    violations.push(format!(
                        "{}:{}: forbidden process-global env mutation `{forbidden}(...)`",
                        rel_display(&path),
                        line_at_offset(&cleaned, abs)
                    ));
                }
                cursor = after;
            }
        }
    }

    assert!(
        violations.is_empty(),
        "process-global env mutation (`set_var` / `remove_var`) is banned in production code and tests:\n{}",
        violations.join("\n")
    );
}

// ============================================================================
// 4. CSS Visual-Language Invariants (INV-UI-01..04)
// ============================================================================

fn active_ui_css_files() -> Vec<PathBuf> {
    let root = repo_root();
    let mut files = collect_files_with_ext(&root.join("src"), "css");
    for app in ACTIVE_GUI_APPS {
        files.extend(collect_files_with_ext(&root.join("bin").join(app), "css"));
    }
    files.retain(|p| {
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        !name.contains("print")
    });
    files
}

fn strip_css_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    while i < len {
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            out.push_str("  ");
            i += 2;
            while i < len {
                if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    out.push_str("  ");
                    i += 2;
                    break;
                }
                if bytes[i] == b'\n' {
                    out.push('\n');
                } else {
                    out.push(' ');
                }
                i += 1;
            }
            continue;
        }
        let ch = src[i..].chars().next().expect("valid UTF-8 char");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

struct CssRuleBlock {
    selector: String,
    body: String,
    body_start_line: usize,
}

fn parse_css_rule_blocks(cleaned: &str) -> Vec<CssRuleBlock> {
    let mut blocks = Vec::new();
    let bytes = cleaned.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut sel_start = 0;

    while i < len {
        if bytes[i] == b'{' {
            let selector = cleaned[sel_start..i].trim().to_owned();
            let body_start = i + 1;
            let body_start_line = line_at_offset(cleaned, body_start);
            let mut depth = 1usize;
            i += 1;
            while i < len && depth > 0 {
                if bytes[i] == b'{' {
                    depth += 1;
                } else if bytes[i] == b'}' {
                    depth -= 1;
                    if depth == 0 {
                        let body = cleaned[body_start..i].to_owned();
                        if selector.starts_with("@media") || selector.starts_with("@supports") {
                            blocks.extend(parse_css_rule_blocks(&body));
                        } else {
                            blocks.push(CssRuleBlock {
                                selector,
                                body,
                                body_start_line,
                            });
                        }
                        sel_start = i + 1;
                        break;
                    }
                }
                i += 1;
            }
        } else if bytes[i] == b';' {
            sel_start = i + 1;
        }
        i += 1;
    }

    blocks
}

fn parse_css_declarations(body: &str, body_start_line: usize) -> Vec<(usize, String, String)> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    for raw_decl in body.split(';') {
        let decl_line = body_start_line + body[..offset].bytes().filter(|&b| b == b'\n').count();
        offset += raw_decl.len() + 1;
        let trimmed = raw_decl.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((prop, val)) = trimmed.split_once(':') else {
            continue;
        };
        let prop = prop.trim().to_ascii_lowercase();
        let val = val.split_whitespace().collect::<Vec<_>>().join(" ");
        out.push((decl_line, prop, val));
    }
    out
}

#[test]
fn css_font_sizes_use_design_tokens() {
    let files = active_ui_css_files();
    assert!(!files.is_empty(), "expected active UI CSS files");

    let mut violations = Vec::new();
    for path in files {
        let rel = rel_display(&path);
        let cleaned = strip_css_comments(&read_text(&path));
        for block in parse_css_rule_blocks(&cleaned) {
            for (line, prop, val) in parse_css_declarations(&block.body, block.body_start_line) {
                if prop != "font-size" {
                    continue;
                }
                let normalized = val.strip_suffix("!important").unwrap_or(&val).trim();
                let allowed = matches!(normalized, "inherit" | "initial" | "unset" | "revert")
                    || normalized.contains("var(--gds-text-")
                    || normalized.contains("var(--gds-list-")
                    || normalized.contains("var(--gds-font-")
                    || normalized.contains("var(--zui-type-");
                if !allowed {
                    violations.push(format!("{rel}:{line}: `font-size: {val}`"));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "INV-UI-01: every non-print CSS `font-size` must use a `--gds-text-*` / `--gds-list-*` / `--gds-font-*` / `--zui-type-*` token:\n{}",
        violations.join("\n")
    );
}

fn contains_hex_color(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
                end += 1;
            }
            let hex_len = end - start;
            let boundary_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
            if matches!(hex_len, 3 | 4 | 6 | 8) && boundary_ok {
                return true;
            }
            i = end;
        } else {
            i += 1;
        }
    }
    false
}

fn contains_functional_color(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    for func in [
        "rgb(", "rgba(", "hsl(", "hsla(", "oklch(", "oklab(", "lab(", "lch(",
    ] {
        let mut cursor = 0;
        while let Some(pos) = lower[cursor..].find(func) {
            let abs = cursor + pos;
            if abs == 0 || !is_ident_continue(lower.as_bytes()[abs - 1]) {
                return true;
            }
            cursor = abs + 1;
        }
    }
    false
}

#[test]
fn css_no_hardcoded_colors() {
    let files = active_ui_css_files();
    let mut violations = Vec::new();

    for path in files {
        let rel = rel_display(&path);
        let cleaned = strip_css_comments(&read_text(&path));
        for block in parse_css_rule_blocks(&cleaned) {
            for (line, prop, val) in parse_css_declarations(&block.body, block.body_start_line) {
                // Allow only the documented `--gds-elevation-*` shadow fallback in `src/ui/primitives/styles.css`.
                if rel == "src/ui/primitives/styles.css"
                    && prop.starts_with("--gds-elevation-")
                    && val.contains("var(--gds-shadow, #000000)")
                {
                    continue;
                }

                let normalized = val.strip_suffix("!important").unwrap_or(&val).trim();
                let raw_named = matches!(
                    prop.as_str(),
                    "color" | "background" | "background-color" | "border-color" | "outline-color"
                ) && matches!(
                    normalized.to_ascii_lowercase().as_str(),
                    "white" | "black"
                );

                if contains_hex_color(&val) || contains_functional_color(&val) || raw_named {
                    violations.push(format!("{rel}:{line}: `{prop}: {val}`"));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "INV-UI-02: non-print CSS must use semantic `--gds-*` / `--zui-*` tokens or `color-mix(...)`, never raw `#hex`/`rgb()`/`rgba()`/`white`/`black`:\n{}",
        violations.join("\n")
    );
}

#[test]
fn css_box_shadows_use_elevation_tokens() {
    let files = active_ui_css_files();
    let mut violations = Vec::new();

    for path in files {
        let rel = rel_display(&path);
        let cleaned = strip_css_comments(&read_text(&path));
        for block in parse_css_rule_blocks(&cleaned) {
            for (line, prop, val) in parse_css_declarations(&block.body, block.body_start_line) {
                if prop != "box-shadow" {
                    continue;
                }
                let normalized = val.strip_suffix("!important").unwrap_or(&val).trim();
                let allowed =
                    normalized == "none" || normalized.starts_with("var(--gds-elevation-");
                if !allowed {
                    violations.push(format!("{rel}:{line}: `box-shadow: {val}`"));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "INV-UI-03: non-print CSS `box-shadow` must be `none` or `var(--gds-elevation-*)`:\n{}",
        violations.join("\n")
    );
}

#[test]
fn css_focus_within_never_draws_outlines() {
    let files = active_ui_css_files();
    let mut violations = Vec::new();

    for path in files {
        let rel = rel_display(&path);
        let cleaned = strip_css_comments(&read_text(&path));
        for block in parse_css_rule_blocks(&cleaned) {
            if !block.selector.contains(":focus-within") {
                continue;
            }
            for (line, prop, val) in parse_css_declarations(&block.body, block.body_start_line) {
                let normalized = val
                    .strip_suffix("!important")
                    .unwrap_or(&val)
                    .trim()
                    .to_ascii_lowercase();
                let forbidden_outline = match prop.as_str() {
                    "outline" | "outline-style" => normalized != "none" && normalized != "0",
                    "outline-width" => normalized != "0" && normalized != "0px",
                    "outline-color" => true,
                    _ => false,
                };
                if forbidden_outline {
                    violations.push(format!(
                        "{rel}:{line}: `{}` sets `{prop}: {val}`",
                        block.selector
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "INV-UI-04: `:focus-within` rules must never draw visual outlines:\n{}",
        violations.join("\n")
    );
}

// ============================================================================
// 5. Repository, Identity & Documentation Hygiene
// ============================================================================

#[test]
fn single_root_license_no_bin_duplicates() {
    let root = repo_root();
    assert!(
        root.join("LICENSE").is_file(),
        "repository root must contain a single canonical LICENSE file"
    );

    let forbidden = ["LICENSE", "NOTICE", "LICENSE-APACHE", "LICENSE-MIT"];
    let mut duplicates = Vec::new();
    let mut stack = vec![root.join("bin")];
    while let Some(dir) = stack.pop() {
        if !dir.exists() {
            continue;
        }
        for entry in fs::read_dir(&dir).expect("read bin dir") {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if path.is_dir() {
                if !matches!(
                    name_str.as_ref(),
                    "target" | "__pycache__" | "node_modules" | ".venv"
                ) {
                    stack.push(path);
                }
            } else if forbidden.contains(&name_str.to_ascii_uppercase().as_str()) {
                duplicates.push(rel_display(&path));
            }
        }
    }

    assert!(
        duplicates.is_empty(),
        "bin/** must not duplicate LICENSE/NOTICE files:\n{}",
        duplicates.join("\n")
    );
}

fn extract_const_str_value(src: &str, const_name: &str) -> String {
    let marker = format!("const {const_name}:");
    let pos = src
        .find(&marker)
        .unwrap_or_else(|| panic!("missing `{marker}` definition"));
    let after = &src[pos + marker.len()..];
    let eq = after.find('=').expect("const `=`");
    let rhs = &after[eq + 1..];
    let q1 = rhs.find('"').expect("opening quote");
    let rest = &rhs[q1 + 1..];
    let q2 = rest.find('"').expect("closing quote");
    rest[..q2].to_owned()
}

#[test]
fn active_gui_app_assets_and_identity() {
    let root = repo_root();
    let namespace = "io.github.GanDesktop.";

    for app in ACTIVE_GUI_APPS {
        let dir = root.join("assets").join(app);
        for required in ["icon-solid.svg", "icon-desktop.svg", "desktop.toml"] {
            let path = dir.join(required);
            assert!(
                path.is_file(),
                "missing required asset {}",
                rel_display(&path)
            );
            let meta = fs::metadata(&path).expect("asset metadata");
            assert!(
                meta.len() > 0,
                "asset {} must be non-empty",
                rel_display(&path)
            );
        }

        let desktop_toml_path = dir.join("desktop.toml");
        let parsed: TomlValue =
            toml::from_str(&read_text(&desktop_toml_path)).unwrap_or_else(|err| {
                panic!("failed to parse {}: {err}", rel_display(&desktop_toml_path))
            });

        let default_name = parsed
            .get("default")
            .and_then(|d| d.get("Name"))
            .and_then(TomlValue::as_str)
            .unwrap_or_else(|| {
                panic!(
                    "missing [default].Name in {}",
                    rel_display(&desktop_toml_path)
                )
            });
        assert!(
            !default_name.trim().is_empty(),
            "[default].Name in {} must be non-empty",
            rel_display(&desktop_toml_path)
        );
        assert!(
            !default_name.starts_with("GDS "),
            "[default].Name in {} must not have a `GDS ` prefix, found `{default_name}`",
            rel_display(&desktop_toml_path)
        );

        if let Some(zh_name) = parsed
            .get("zh_CN")
            .and_then(|z| z.get("Name"))
            .and_then(TomlValue::as_str)
        {
            assert!(
                !zh_name.trim().is_empty(),
                "[zh_CN].Name in {} must be non-empty",
                rel_display(&desktop_toml_path)
            );
            assert!(
                !zh_name.starts_with("GDS "),
                "[zh_CN].Name in {} must not have a `GDS ` prefix, found `{zh_name}`",
                rel_display(&desktop_toml_path)
            );
        }
    }

    let id_checks = [
        ("bin/files/src/shared.rs", "APP_ID"),
        ("bin/files/src/shared.rs", "PICKER_APP_ID"),
        ("bin/images/src/app/config.rs", "STANDARD_APP_ID"),
        ("bin/images/src/app/config.rs", "CAPTURE_APP_ID"),
        ("bin/mail/src/app/desktop.rs", "ID"),
        ("bin/calendar/src/app/cli.rs", "APP_ID"),
        ("bin/calendar/src/entities/dbus_app.rs", "APP_BUS_NAME"),
    ];
    for (rel_path, const_name) in id_checks {
        let src = read_text(&root.join(rel_path));
        let id = extract_const_str_value(&src, const_name);
        assert!(
            id.starts_with(namespace),
            "{rel_path}::{const_name} = `{id}` must start with `{namespace}`"
        );
    }

    // Calendar freedesktop desktop entry identity (assets/icons/desktop.toml are checked above).
    let cal_desktop = root.join("assets/calendar/io.github.GanDesktop.GdsCalendar.desktop");
    assert!(
        cal_desktop.is_file(),
        "missing calendar desktop file {}",
        rel_display(&cal_desktop)
    );
    let cal_desktop_raw = read_text(&cal_desktop);
    let mut cal_in_entry = false;
    let mut cal_name = None;
    let mut cal_zh_name = None;
    let mut cal_icon = None;
    let mut cal_wm_class = None;
    for line in cal_desktop_raw.lines().map(str::trim) {
        if line.starts_with('[') {
            cal_in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !cal_in_entry {
            continue;
        }
        if let Some(v) = line.strip_prefix("Name=") {
            cal_name = Some(v.trim());
        } else if let Some(v) = line.strip_prefix("Name[zh_CN]=") {
            cal_zh_name = Some(v.trim());
        } else if let Some(v) = line.strip_prefix("Icon=") {
            cal_icon = Some(v.trim());
        } else if let Some(v) = line.strip_prefix("StartupWMClass=") {
            cal_wm_class = Some(v.trim());
        }
    }
    let cal_name = cal_name.expect("missing Name= in calendar .desktop");
    assert!(
        !cal_name.is_empty() && !cal_name.starts_with("GDS "),
        "calendar .desktop Name= must be non-empty without `GDS ` prefix, found `{cal_name}`"
    );
    let cal_zh_name = cal_zh_name.expect("missing Name[zh_CN]= in calendar .desktop");
    assert!(
        !cal_zh_name.is_empty() && !cal_zh_name.starts_with("GDS "),
        "calendar .desktop Name[zh_CN]= must be non-empty without `GDS ` prefix, found `{cal_zh_name}`"
    );
    assert_eq!(
        cal_icon,
        Some("io.github.GanDesktop.GdsCalendar"),
        "calendar .desktop Icon= must equal io.github.GanDesktop.GdsCalendar"
    );
    assert_eq!(
        cal_wm_class,
        Some("io.github.GanDesktop.GdsCalendar"),
        "calendar .desktop StartupWMClass= must equal io.github.GanDesktop.GdsCalendar"
    );

    let metainfo_files = collect_files_with_ext(&root.join("assets"), "xml");
    let mut checked_metainfo = 0usize;
    for path in metainfo_files {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.ends_with(".metainfo.xml") {
            continue;
        }
        checked_metainfo += 1;
        let xml = read_text(&path);
        let start = xml
            .find("<id>")
            .unwrap_or_else(|| panic!("{} missing <id> element", rel_display(&path)))
            + "<id>".len();
        let end = xml[start..]
            .find("</id>")
            .unwrap_or_else(|| panic!("{} missing </id> closing tag", rel_display(&path)))
            + start;
        let id = xml[start..end].trim();
        assert!(
            id.starts_with(namespace),
            "{} <id>{id}</id> must start with `{namespace}`",
            rel_display(&path)
        );
    }
    assert!(
        checked_metainfo >= 2,
        "expected AppStream .metainfo.xml files under assets/*/"
    );
}

fn tracked_markdown_files() -> Vec<PathBuf> {
    let root = repo_root();
    let mut unique = BTreeSet::new();
    // Always walk `examples/**/*.md` on disk so prototype READMEs (e.g. `examples/calendar/README.md`)
    // are link-checked even before they are committed to git.
    for path in collect_files_with_ext(&root.join("examples"), "md") {
        unique.insert(path);
    }

    if let Ok(out) = Command::new("git")
        .current_dir(&root)
        .args(["ls-files", "*.md"])
        .output()
        && out.status.success()
    {
        for path in String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| root.join(l))
            .filter(|p| p.is_file())
        {
            unique.insert(path);
        }
        return unique.into_iter().collect();
    }

    // Fallback when `.git` is unavailable (e.g., Nix source tarballs)
    for entry in fs::read_dir(&root).expect("read repo root") {
        let path = entry.expect("dir entry").path();
        if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("md") {
            unique.insert(path);
        }
    }
    for path in collect_files_with_ext(&root.join("docs"), "md") {
        unique.insert(path);
    }
    for entry in fs::read_dir(root.join("bin")).expect("read bin dir") {
        let app_dir = entry.expect("bin entry").path();
        if !app_dir.is_dir() {
            continue;
        }
        let readme = app_dir.join("README.md");
        if readme.is_file() {
            unique.insert(readme);
        }
        for path in collect_files_with_ext(&app_dir.join("docs"), "md") {
            unique.insert(path);
        }
    }
    unique.into_iter().collect()
}

fn extract_markdown_links(md: &str) -> Vec<(usize, String)> {
    let mut links = Vec::new();
    let mut in_fence: Option<(char, usize)> = None;

    for (idx, line) in md.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim_start();
        if let Some((fence_ch, fence_len)) = in_fence {
            let count = trimmed.chars().take_while(|&c| c == fence_ch).count();
            if count >= fence_len && trimmed[count..].trim().is_empty() {
                in_fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fence_ch = trimmed.chars().next().expect("fence char");
            let fence_len = trimmed.chars().take_while(|&c| c == fence_ch).count();
            in_fence = Some((fence_ch, fence_len));
            continue;
        }

        // Strip inline code spans `` `...` `` before scanning markdown links.
        let bytes = line.as_bytes();
        let len = bytes.len();
        let mut i = 0;
        let mut in_code: Option<usize> = None;

        while i < len {
            if bytes[i] == b'`' {
                let mut ticks = 0;
                while i + ticks < len && bytes[i + ticks] == b'`' {
                    ticks += 1;
                }
                match in_code {
                    Some(open_ticks) if open_ticks == ticks => in_code = None,
                    None => in_code = Some(ticks),
                    _ => {}
                }
                i += ticks;
                continue;
            }
            if in_code.is_some() {
                i += 1;
                continue;
            }

            if bytes[i] == b']' && i + 1 < len && bytes[i + 1] == b'(' {
                // Skip reference-style or unclosed; parse balanced `(...)` target.
                let mut j = i + 2;
                let mut depth = 1usize;
                let mut target_end = None;
                while j < len {
                    match bytes[j] {
                        b'\\' if j + 1 < len => j += 2,
                        b'(' => {
                            depth += 1;
                            j += 1;
                        }
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                target_end = Some(j);
                                break;
                            }
                            j += 1;
                        }
                        _ => j += 1,
                    }
                }
                if let Some(end) = target_end {
                    let raw = line[i + 2..end].trim();
                    let dest = if let Some(inner) = raw.strip_prefix('<') {
                        inner.split('>').next().unwrap_or("")
                    } else {
                        raw.split_whitespace().next().unwrap_or("")
                    };
                    if !dest.is_empty() {
                        links.push((line_no, dest.to_owned()));
                    }
                    i = end + 1;
                    continue;
                }
            }
            i += 1;
        }
    }

    links
}

#[test]
fn no_broken_relative_markdown_links() {
    let md_files = tracked_markdown_files();
    let mut broken = Vec::new();

    for md_path in md_files {
        let parent = md_path.parent().expect("markdown file parent");
        let content = read_text(&md_path);
        for (line, target) in extract_markdown_links(&content) {
            if target.starts_with('#')
                || target.starts_with("http://")
                || target.starts_with("https://")
                || target.starts_with("mailto:")
                || target.starts_with("file://")
                || target.starts_with("data:")
                || target.starts_with("tel:")
            {
                continue;
            }
            let without_frag = target.split('#').next().unwrap_or("");
            let without_query = without_frag.split('?').next().unwrap_or("");
            if without_query.is_empty() {
                continue;
            }
            let decoded = without_query.replace("%20", " ");
            let resolved = parent.join(&decoded);
            if !resolved.exists() {
                broken.push(format!(
                    "{}:{line}: broken link `{target}`",
                    rel_display(&md_path)
                ));
            }
        }
    }

    assert!(
        broken.is_empty(),
        "found broken relative Markdown links:\n{}",
        broken.join("\n")
    );
}

#[test]
fn i18n_markdown_mirrors_english() {
    let root = repo_root();
    let md_files = tracked_markdown_files();
    let mut violations = Vec::new();

    for md_path in &md_files {
        let rel = rel_display(md_path);
        let parts: Vec<&str> = rel.split('/').collect();
        let Some(i18n_idx) = parts.iter().position(|&c| c == "i18n") else {
            continue;
        };
        if parts.len() <= i18n_idx + 2 {
            violations.push(format!("{rel}: malformed i18n path"));
            continue;
        }
        let prefix = parts[..i18n_idx].join("/");
        let tail = parts[i18n_idx + 2..].join("/");

        let primary_en = if prefix.is_empty() {
            root.join(&tail)
        } else {
            root.join(&prefix).join(&tail)
        };

        let app_readme_en = if tail == "README.md"
            && parts.len() >= 3
            && parts[0] == "bin"
            && i18n_idx == 3
            && parts[2] == "docs"
        {
            Some(root.join("bin").join(parts[1]).join("README.md"))
        } else {
            None
        };

        let exists = primary_en.is_file() || app_readme_en.as_ref().is_some_and(|p| p.is_file());
        if !exists {
            violations.push(format!(
                "{rel}: missing English mirror `{}`",
                rel_display(&primary_en)
            ));
        }
    }

    assert!(
        violations.is_empty(),
        "every tracked i18n/<lang>/<file>.md must mirror an English counterpart:\n{}",
        violations.join("\n")
    );
}

// ============================================================================
// 6. Ablation-Derived Recurring Failure Mode Guards (No New sleeps / Monoliths)
// ============================================================================

#[test]
fn no_sleep_in_rust_unit_tests() {
    let root = repo_root();
    let mut violations = Vec::new();

    for base in [
        "src",
        "bin/files/src",
        "bin/images/src",
        "bin/mail/src",
        "bin/portal/src",
        "bin/calendar/src",
    ] {
        for path in collect_files_with_ext(&root.join(base), "rs") {
            let rel = rel_display(&path);
            let is_unit_test = path.file_name().and_then(|n| n.to_str()) == Some("tests.rs")
                || rel.contains("/tests/")
                || rel.ends_with("_tests.rs");
            if !is_unit_test {
                continue;
            }
            let cleaned = strip_rust_comments_and_strings(&read_text(&path));
            for (line_idx, line) in cleaned.lines().enumerate() {
                if line.contains("thread::sleep")
                    || line.contains("time::sleep")
                    || contains_word_token(line, "sleep")
                        && (line.contains("sleep(") || line.contains("::sleep"))
                {
                    violations.push(format!("{rel}:{}: `{}`", line_idx + 1, line.trim()));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "unit tests must synchronize deterministically without sleep() (0 exceptions allowed):\n{}",
        violations.join("\n")
    );
}

const MAX_PRODUCTION_RS_LINES: usize = 800;

/// Shrinking ratchet of legacy >800-line production `.rs` files (excluding generated tables).
/// New modules must decompose into cohesive peer submodules rather than single-file monoliths.
const LEGACY_OVERSIZED_PROD_FILES: &[&str] = &[
    "bin/files/src/entities/file/api/directory.rs",
    "bin/files/src/features/file_operations/paste.rs",
    "bin/files/src/pages/workspace/e2e/scenarios/gallery.rs",
    "bin/files/src/pages/workspace/navigation/enrichment.rs",
    "bin/files/src/pages/workspace/navigation/tabs.rs",
    "bin/files/src/pages/workspace/operations/local.rs",
    "bin/files/src/pages/workspace/operations/paste.rs",
    "bin/files/src/pages/workspace/panes/drag/coordinator/session.rs",
    "bin/files/src/pages/workspace/panes/inspection/basic.rs",
    "bin/files/src/pages/workspace/panes/inspection/editor.rs",
    "bin/files/src/pages/workspace/panes/menus/custom_actions.rs",
    "bin/files/src/pages/workspace/panes/menus/entries.rs",
    "bin/files/src/pages/workspace/panes/status.rs",
    "bin/files/src/pages/workspace/panes/terminals/dock.rs",
    "bin/files/src/pages/workspace/projection/rows.rs",
    "bin/files/src/pages/workspace/shell/chrome/sidebar.rs",
    "bin/files/src/pages/workspace/shell/collections.rs",
    "bin/files/src/pages/workspace/shell/keyboard.rs",
    "bin/files/src/pages/workspace/shell/view.rs",
    "bin/files/src/pages/workspace/shell/view/list.rs",
    "bin/files/src/pages/workspace/state/model.rs",
    "bin/files/src/shared/lib/selection.rs",
    "bin/images/src/entities/document/annotation.rs",
    "bin/images/src/features/edit_canvas/tool_fsm/fsm.rs",
    "bin/images/src/pages/workspace/ui.rs",
    "bin/images/src/pages/workspace/ui/canvas.rs",
    "bin/images/src/pages/workspace/ui/chrome/dialogs.rs",
    "bin/images/src/pages/workspace/ui/inspector/style.rs",
    "bin/images/src/pages/workspace/ui/workflows.rs",
    "bin/mail/src/features/render/blitz.rs",
    "bin/mail/src/pages/mailbox/contacts/manager.rs",
    "bin/mail/src/pages/mailbox/document.rs",
    "bin/mail/src/pages/mailbox/e2e/scenarios.rs",
    "src/service/desktop/client.rs",
    "src/service/desktop/recent_files.rs",
    "src/service/file_inspection/thumbnail/cache.rs",
    "src/service/image/metadata/exif_ifd.rs",
    "src/service/plugins_js/bindings.rs",
    "src/service/plugins_js/runtime.rs",
    "src/ui/feedback/notifications.rs",
    "src/ui/forms/field/search_choice.rs",
    "src/ui/forms/settings/appearance.rs",
    "src/ui/primitives/themed_icon.rs",
    "src/ui/views/file_inspection/cache.rs",
    "src/ui/views/terminal/view.rs",
];

#[test]
fn no_new_oversized_production_monoliths() {
    let root = repo_root();
    let expected: BTreeSet<&str> = LEGACY_OVERSIZED_PROD_FILES.iter().copied().collect();
    let mut actual = BTreeMap::new();

    for base in [
        "src",
        "bin/files/src",
        "bin/images/src",
        "bin/mail/src",
        "bin/portal/src",
        "bin/calendar/src",
    ] {
        for path in collect_files_with_ext(&root.join(base), "rs") {
            let rel = rel_display(&path);
            let is_test = path.file_name().and_then(|n| n.to_str()) == Some("tests.rs")
                || rel.contains("/tests/")
                || rel.ends_with("_tests.rs");
            let is_generated = rel.ends_with("/generated.rs");
            if is_test || is_generated {
                continue;
            }
            let line_count = read_text(&path).lines().count();
            if line_count > MAX_PRODUCTION_RS_LINES {
                actual.insert(rel, line_count);
            }
        }
    }

    let new_violations: Vec<String> = actual
        .iter()
        .filter(|(rel, _)| !expected.contains(rel.as_str()))
        .map(|(rel, lines)| format!("{rel} ({lines} lines > {MAX_PRODUCTION_RS_LINES})"))
        .collect();
    assert!(
        new_violations.is_empty(),
        "new production modules must decompose into peer submodules (<= {MAX_PRODUCTION_RS_LINES} lines):\n{}",
        new_violations.join("\n")
    );

    let retired: Vec<&&str> = expected
        .iter()
        .filter(|rel| !actual.contains_key(**rel))
        .collect();
    assert!(
        retired.is_empty(),
        "split modules now <= {MAX_PRODUCTION_RS_LINES} lines must be removed from LEGACY_OVERSIZED_PROD_FILES:\n{}",
        retired.iter().map(|s| **s).collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn nix_package_fileset_and_e2e_harness_paths_exist() {
    let root = repo_root();

    let nix_pkg = read_text(&root.join("packaging/nix/package.nix"));
    let fileset_block = nix_pkg
        .split("lib.fileset.unions [")
        .nth(1)
        .and_then(|rest| rest.split("];").next())
        .expect("packaging/nix/package.nix must declare lib.fileset.unions [ ... ];");

    let mut nix_roots = Vec::new();
    for line in fileset_block.lines() {
        let trimmed = line.trim();
        if let Some(rel) = trimmed.strip_prefix("../../") {
            assert!(
                root.join(rel).exists(),
                "packaging/nix/package.nix references missing path `{rel}`"
            );
            nix_roots.push(rel.to_owned());
        }
    }
    assert!(
        !nix_roots.is_empty(),
        "expected non-empty lib.fileset.unions roots in packaging/nix/package.nix"
    );

    let portal_nix = read_text(&root.join("packaging/nix/portal/package.nix"));
    let portal_block = portal_nix
        .split("lib.fileset.unions [")
        .nth(1)
        .and_then(|rest| rest.split("];").next())
        .expect("packaging/nix/portal/package.nix must declare lib.fileset.unions [ ... ];");
    for line in portal_block.lines() {
        let trimmed = line.trim();
        if let Some(rel) = trimmed.strip_prefix("../../../") {
            assert!(
                root.join(rel).exists(),
                "packaging/nix/portal/package.nix references missing path `{rel}`"
            );
        }
    }

    let manifest: toml::Value =
        toml::from_str(&read_text(&root.join("Cargo.toml"))).expect("valid root Cargo.toml");
    let apps = manifest
        .get("package")
        .and_then(|p| p.get("metadata"))
        .and_then(|m| m.get("gds"))
        .and_then(|g| g.get("about"))
        .and_then(|a| a.get("applications"))
        .and_then(toml::Value::as_table)
        .expect("[package.metadata.gds.about.applications] table must exist");

    for (app_name, entry) in apps {
        let icon = entry
            .get("icon")
            .and_then(toml::Value::as_str)
            .unwrap_or_else(|| panic!("about application `{app_name}` missing `icon`"));
        assert!(
            root.join(icon).is_file(),
            "about application `{app_name}` icon `{icon}` does not exist on disk"
        );
        let covered = nix_roots
            .iter()
            .any(|prefix| icon == prefix || icon.starts_with(&format!("{prefix}/")));
        assert!(
            covered,
            "about application `{app_name}` icon `{icon}` is not covered by packaging/nix/package.nix lib.fileset.unions ({nix_roots:?}); build.rs will fail in Nix/NUR builds"
        );
    }

    let files_runner = read_text(&root.join("bin/files/tests/run.py"));
    let tar_block = files_runner
        .split("source.tar.gz\"),")
        .nth(1)
        .and_then(|rest| rest.split("],").next())
        .expect("bin/files/tests/run.py must archive source.tar.gz path list");
    for line in tar_block.lines() {
        let trimmed = line.trim().trim_end_matches(',');
        if let Some(rel) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            assert!(
                root.join(rel).exists(),
                "bin/files/tests/run.py archives non-existent path `{rel}`"
            );
        }
    }
}

/// Shrinking ratchet of production files using `tokio::sync::Mutex`.
/// Stateful async services must use lock-free `mpsc::Sender<Command>` Actor tasks (or short
/// synchronous `std::sync::Mutex` critical sections dropped before `.await`).
const LEGACY_TOKIO_ASYNC_MUTEX_FILES: &[&str] = &[
    "bin/files/src/entities/location/places.rs",
    "src/service/plugins_js/runtime.rs",
    "src/service/remote/keyring.rs",
];

/// External-type extension traits permitted in production code (`*Ext` on unmodifiable external types).
/// Never declare singleton `XxxExt` traits on first-party structs or enums; use inherent `impl` blocks
/// or borrow-isolated contextual accessors.
const ALLOWED_EXTERNAL_EXTENSION_TRAIT_FILES: &[&str] = &["src/appearance/theme/color.rs"];

#[test]
fn positive_design_pattern_ratchets_and_agents_exemplars() {
    let root = repo_root();

    // 1. Every repository file path cited in `agents.md` must exist on disk so exemplar pointers never rot.
    let agents_md = read_text(&root.join("agents.md"));
    let mut rest = agents_md.as_str();
    let mut checked_exemplars = 0usize;
    while let Some(open) = rest.find('`') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('`') else {
            break;
        };
        let span = &after_open[..close];
        rest = &after_open[close + 1..];
        if (span.starts_with("src/")
            || span.starts_with("bin/")
            || span.starts_with("examples/")
            || span.starts_with("tests/"))
            && !span.contains('*')
            && !span.contains('<')
            && !span.contains(' ')
        {
            assert!(
                root.join(span).exists(),
                "agents.md cites non-existent repository path `{span}`"
            );
            checked_exemplars += 1;
        }
    }
    assert!(
        checked_exemplars >= 6,
        "expected agents.md to cite canonical repository exemplar paths (found {checked_exemplars})"
    );

    // 2. Scan production Rust files for Actor / Dispatch / Accessor anti-pattern regressions.
    let expected_async_mutex: BTreeSet<&str> =
        LEGACY_TOKIO_ASYNC_MUTEX_FILES.iter().copied().collect();
    let allowed_ext_traits: BTreeSet<&str> = ALLOWED_EXTERNAL_EXTENSION_TRAIT_FILES
        .iter()
        .copied()
        .collect();

    let mut actual_async_mutex = BTreeSet::new();
    let mut async_trait_violations = Vec::new();
    let mut ext_trait_violations = Vec::new();

    for base in [
        "src",
        "bin/files/src",
        "bin/images/src",
        "bin/mail/src",
        "bin/portal/src",
        "bin/calendar/src",
    ] {
        for path in collect_files_with_ext(&root.join(base), "rs") {
            let rel = rel_display(&path);
            let is_test = path.file_name().and_then(|n| n.to_str()) == Some("tests.rs")
                || rel.contains("/tests/")
                || rel.ends_with("_tests.rs");
            if is_test {
                continue;
            }
            let cleaned = strip_rust_comments_and_strings(&read_text(&path));
            if cleaned.contains("tokio::sync::Mutex") {
                actual_async_mutex.insert(rel.clone());
            }
            for (idx, line) in cleaned.lines().enumerate() {
                if contains_word_token(line, "async_trait") {
                    async_trait_violations.push(format!("{rel}:{}: `{}`", idx + 1, line.trim()));
                }
                if let Some(pos) = line.find("trait ") {
                    let after = &line[pos + "trait ".len()..];
                    let ident: String = after
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    if ident.ends_with("Ext") && !allowed_ext_traits.contains(rel.as_str()) {
                        ext_trait_violations.push(format!("{rel}:{}: `trait {ident}`", idx + 1));
                    }
                }
            }
        }
    }

    assert!(
        async_trait_violations.is_empty(),
        "prefer closed enum dispatch or native `async fn` / `impl Future` / `BoxFuture` over `#[async_trait]` (see agents.md):\n{}",
        async_trait_violations.join("\n")
    );

    let new_async_mutex: Vec<&String> = actual_async_mutex
        .iter()
        .filter(|rel| !expected_async_mutex.contains(rel.as_str()))
        .collect();
    assert!(
        new_async_mutex.is_empty(),
        "do not introduce new `tokio::sync::Mutex` over shared state; spawn a lock-free `mpsc::Sender<Command>` Actor task or drop a short `std::sync::Mutex` guard before `.await` (see agents.md):\n{}",
        new_async_mutex
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
    let retired_async_mutex: Vec<&&str> = expected_async_mutex
        .iter()
        .filter(|rel| !actual_async_mutex.contains(**rel))
        .collect();
    assert!(
        retired_async_mutex.is_empty(),
        "remove retired files from LEGACY_TOKIO_ASYNC_MUTEX_FILES:\n{}",
        retired_async_mutex
            .iter()
            .map(|s| **s)
            .collect::<Vec<_>>()
            .join("\n")
    );

    assert!(
        ext_trait_violations.is_empty(),
        "never bolt singleton `XxxExt` traits onto first-party types; use inherent `impl` blocks or borrow-isolated contextual accessors (see agents.md):\n{}",
        ext_trait_violations.join("\n")
    );
}
