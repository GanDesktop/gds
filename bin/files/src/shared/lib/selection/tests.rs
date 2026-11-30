use super::{Selection, SelectionBacking};
use std::{
    cell::Cell,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
};

#[test]
fn preserves_insertion_order_and_deduplicates() {
    let mut selection = Selection::<&str>::default();
    assert!(selection.is_empty());
    assert_eq!(selection.len(), 0);

    selection.replace(["beta", "alpha", "beta", "gamma", "alpha"]);
    assert_eq!(selection, vec!["beta", "alpha", "gamma"]);
    assert_eq!(selection.as_slice(), &["beta", "alpha", "gamma"]);
    assert_eq!(selection.first(), Some(&"beta"));
    assert_eq!(selection.last(), Some(&"gamma"));
    assert!(!selection.insert("alpha"));
    assert!(selection.insert("delta"));
    assert_eq!(selection, vec!["beta", "alpha", "gamma", "delta"]);

    assert!(!selection.toggle("alpha"));
    assert_eq!(selection, vec!["beta", "gamma", "delta"]);
    assert!(selection.toggle("alpha"));
    assert_eq!(selection, vec!["beta", "gamma", "delta", "alpha"]);
}

#[test]
fn supports_borrowed_path_lookup_and_collapses_when_empty() {
    let mut selection = Selection::new();
    let alpha = PathBuf::from("/workspace/alpha.txt");
    let beta = PathBuf::from("/workspace/beta.txt");
    selection.replace([alpha.clone(), beta.clone()]);

    assert!(selection.contains(Path::new("/workspace/alpha.txt")));
    assert!(selection.contains(&beta));
    assert!(!selection.contains(Path::new("/workspace/missing.txt")));

    assert!(selection.remove(Path::new("/workspace/alpha.txt")));
    assert!(!selection.contains(Path::new("/workspace/alpha.txt")));
    assert_eq!(selection, vec![beta]);

    assert!(selection.remove(Path::new("/workspace/beta.txt")));
    assert!(selection.is_empty());
}

#[test]
fn cow_mutations_preserve_shared_allocation_on_no_ops() {
    let mut selection = Selection::new();
    selection.set_single(String::from("first"));
    let snapshot = selection.clone();
    assert!(selection.ptr_eq(&snapshot));

    selection.set_single(String::from("first"));
    assert!(selection.ptr_eq(&snapshot));

    assert!(!selection.insert(String::from("first")));
    assert!(!selection.remove("absent"));
    selection.retain(|item| !item.is_empty());
    assert!(selection.ptr_eq(&snapshot));

    assert!(selection.insert(String::from("second")));
    assert_eq!(
        selection,
        vec![String::from("first"), String::from("second")]
    );
    assert_eq!(snapshot, vec![String::from("first")]);
    assert!(!selection.ptr_eq(&snapshot));

    selection.retain(|_| false);
    assert!(selection.is_empty());
}

#[derive(Debug, Eq)]
struct CountedKey(usize);

thread_local! {
    static KEY_VISITS: Cell<usize> = const { Cell::new(0) };
}

impl PartialEq for CountedKey {
    fn eq(&self, other: &Self) -> bool {
        KEY_VISITS.set(KEY_VISITS.get() + 1);
        self.0 == other.0
    }
}

impl Hash for CountedKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        KEY_VISITS.set(KEY_VISITS.get() + 1);
        self.0.hash(state);
    }
}

impl Clone for CountedKey {
    fn clone(&self) -> Self {
        KEY_VISITS.set(KEY_VISITS.get() + 1);
        Self(self.0)
    }
}

#[test]
fn set_membership_does_not_scan_the_selection() {
    let selection: Selection<_> = (0..4096).map(CountedKey).collect();
    KEY_VISITS.set(0);
    assert!(!selection.contains(&CountedKey(4096)));
    assert!(
        KEY_VISITS.get() < 128,
        "lookup visited {} keys",
        KEY_VISITS.get()
    );
}

#[test]
fn range_updates_share_items_and_membership_uses_the_backing_index() {
    let backing = SelectionBacking::from_items((0..4096).map(CountedKey));
    let mut selection = Selection::new();
    KEY_VISITS.set(0);
    selection.set_range(&backing, 0, 4095);
    selection.set_range(&backing, 1, 4094);
    assert_eq!(KEY_VISITS.get(), 0, "setting range bounds visited keys");
    assert!(selection.contains(&CountedKey(4094)));
    assert!(!selection.contains(&CountedKey(4095)));
    assert!(!selection.contains(&CountedKey(4096)));
    assert!(
        KEY_VISITS.get() < 128,
        "membership visited {} keys",
        KEY_VISITS.get()
    );
}

#[test]
fn backing_keeps_the_first_position_of_duplicate_keys() {
    let backing = SelectionBacking::from_items(["b", "a", "b", "c"]);
    assert_eq!(backing.items(), &["b", "a", "c"]);
    assert_eq!(backing.position(&"b"), Some(0));
    assert_eq!(backing.position(&"c"), Some(2));
    assert_eq!(backing.position(&"missing"), None);
}

#[test]
fn range_transitions_cleanly_across_retain_toggle_insert_and_remove() {
    let backing = SelectionBacking::from_items(["a", "b", "c", "d", "e"]);
    let mut selection = Selection::new();
    selection.set_range(&backing, 1, 3);
    assert_eq!(selection.as_slice(), &["b", "c", "d"]);
    assert!(!selection.contains(&"a"));
    assert!(selection.contains(&"b"));
    assert!(selection.contains(&"d"));
    assert!(!selection.contains(&"e"));

    // No-op retain keeps the zero-copy Range representation intact.
    let snapshot = selection.clone();
    selection.retain(|item| *item != "z");
    assert!(selection.ptr_eq(&snapshot));

    // Toggle off an interior element materializes a Set without mutating the snapshot.
    assert!(!selection.toggle("c"));
    assert_eq!(selection.as_slice(), &["b", "d"]);
    assert_eq!(snapshot.as_slice(), &["b", "c", "d"]);

    // Insert appends in order.
    assert!(selection.insert("a"));
    assert_eq!(selection.as_slice(), &["b", "d", "a"]);

    // Out-of-bounds or inverted range collapses to Empty.
    selection.set_range(&backing, 3, 1);
    assert!(selection.is_empty());
    selection.set_range(&backing, 0, 10);
    assert!(selection.is_empty());
}

#[test]
fn replacing_a_single_selection_preserves_the_previous_snapshot() {
    let mut selection = Selection::new();
    selection.set_single("alpha");
    let previous = selection.clone();
    selection.set_single("beta");
    assert_eq!(previous.as_slice(), &["alpha"]);
    assert_eq!(selection.as_slice(), &["beta"]);
}

#[test]
fn range_boundary_edits_preserve_order_and_compaction_releases_the_backing() {
    let backing = SelectionBacking::from_items(["a", "b", "c", "d", "e", "f"]);
    let mut selection = Selection::new();
    selection.set_range(&backing, 1, 3);
    assert_eq!(selection.as_slice(), &["b", "c", "d"]);

    assert!(selection.insert("e"));
    assert_eq!(selection.as_slice(), &["b", "c", "d", "e"]);

    assert!(selection.remove(&"b"));
    assert_eq!(selection.as_slice(), &["c", "d", "e"]);
    assert!(selection.remove(&"e"));
    assert_eq!(selection.as_slice(), &["c", "d"]);

    selection.set_range(&backing, 0, 5);
    let mut calls = 0usize;
    selection.retain(|item| {
        calls += 1;
        matches!(*item, "b" | "c" | "d")
    });
    assert_eq!(calls, 6);
    assert_eq!(selection.as_slice(), &["b", "c", "d"]);

    // Compacting detaches SelectionBacking while preserving exact order.
    let weak_backing = std::sync::Arc::downgrade(&backing);
    drop(backing);
    assert!(weak_backing.upgrade().is_some());
    selection.compact();
    assert!(weak_backing.upgrade().is_none());
    assert_eq!(selection.as_slice(), &["b", "c", "d"]);
}

#[test]
fn compacting_a_single_row_keeps_its_value_and_releases_its_backing() {
    let backing = SelectionBacking::from_items(["a", "b", "c"]);
    let other = SelectionBacking::from_items(["a", "b", "c"]);
    let weak = std::sync::Arc::downgrade(&backing);
    let mut selection = Selection::new();
    selection.set_range(&backing, 1, 1);
    assert_eq!(selection.range_on(&backing), Some(1..=1));
    assert_eq!(selection.range_on(&other), None);
    drop(backing);
    selection.compact();
    assert_eq!(selection.as_slice(), &["b"]);
    assert!(weak.upgrade().is_none());
}
