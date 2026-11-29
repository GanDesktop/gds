use super::{Repr, Selection, SelectionBacking};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[test]
fn preserves_insertion_order_and_deduplicates() {
    let mut selection = Selection::<&str>::default();
    assert!(selection.is_empty());
    assert_eq!(selection.len(), 0);
    assert!(matches!(selection.repr, Repr::Empty));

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
    assert!(matches!(selection.repr, Repr::Empty));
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
    assert!(matches!(selection.repr, Repr::Empty));
}

#[test]
fn large_selection_lookup_and_retain_scale_without_quadratic_scans() {
    let mut selection: Selection<PathBuf> = (0..10_000)
        .map(|index| PathBuf::from(format!("/srv/files/entry-{index}.dat")))
        .collect();
    assert_eq!(selection.len(), 10_000);
    assert!(selection.contains(Path::new("/srv/files/entry-0.dat")));
    assert!(selection.contains(Path::new("/srv/files/entry-4096.dat")));
    assert!(selection.contains(Path::new("/srv/files/entry-9999.dat")));
    assert!(!selection.contains(Path::new("/srv/files/entry-10000.dat")));

    let shared = selection.clone();
    selection.retain(|path| !path.as_os_str().is_empty());
    assert!(selection.ptr_eq(&shared));

    let visible: HashSet<PathBuf> = [
        PathBuf::from("/srv/files/entry-5.dat"),
        PathBuf::from("/srv/files/entry-500.dat"),
        PathBuf::from("/srv/files/entry-9995.dat"),
    ]
    .into_iter()
    .collect();
    selection.retain(|path| visible.contains(path));
    assert_eq!(
        selection,
        vec![
            PathBuf::from("/srv/files/entry-5.dat"),
            PathBuf::from("/srv/files/entry-500.dat"),
            PathBuf::from("/srv/files/entry-9995.dat"),
        ]
    );
    assert_eq!(shared.len(), 10_000);
}

#[test]
fn backing_deduplicates_and_supports_constant_time_range_selection() {
    let backing = SelectionBacking::from_items([
        PathBuf::from("/srv/a"),
        PathBuf::from("/srv/b"),
        PathBuf::from("/srv/a"),
        PathBuf::from("/srv/c"),
    ]);
    assert_eq!(backing.len(), 3);
    assert!(!backing.is_empty());
    assert_eq!(backing.position(Path::new("/srv/a")), Some(0));
    assert_eq!(backing.position(Path::new("/srv/b")), Some(1));
    assert_eq!(backing.position(Path::new("/srv/c")), Some(2));
    assert_eq!(backing.position(Path::new("/srv/missing")), None);

    let large_backing = SelectionBacking::from_items(
        (0..10_000).map(|index| PathBuf::from(format!("/srv/files/entry-{index}.dat"))),
    );
    let mut selection = Selection::new();
    let mut previous = Selection::new();
    for end in 0..1_000 {
        selection.set_range(&large_backing, 0, end);
        assert_eq!(selection.len(), end + 1);
        assert!(selection.contains(Path::new("/srv/files/entry-0.dat")));
        assert!(selection.contains(Path::new(&format!("/srv/files/entry-{end}.dat"))));
        assert!(!selection.contains(Path::new(&format!("/srv/files/entry-{}.dat", end + 1))));
        assert_ne!(selection, previous);
        previous = selection.clone();
        assert!(selection.ptr_eq(&previous));
        assert_eq!(selection, previous);
    }
    assert_eq!(selection.as_slice(), &large_backing.items()[0..=999]);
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
    assert!(matches!(selection.repr, Repr::Range { .. }));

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
fn single_representation_reuses_unique_arc_and_avoids_hash_sets() {
    let mut selection = Selection::new();
    selection.set_single(String::from("alpha"));
    let Repr::Single(first_arc) = &selection.repr else {
        panic!("single selection must use Repr::Single");
    };
    let first_ptr = std::sync::Arc::as_ptr(first_arc);

    // Unique Single mutates in place without allocating a new Arc.
    selection.set_single(String::from("beta"));
    let Repr::Single(second_arc) = &selection.repr else {
        panic!("single selection must remain Repr::Single");
    };
    assert_eq!(std::sync::Arc::as_ptr(second_arc), first_ptr);
    assert_eq!(selection.as_slice(), &[String::from("beta")]);

    // Shared Single copies on write without mutating the snapshot.
    let snapshot = selection.clone();
    assert!(selection.ptr_eq(&snapshot));
    selection.set_single(String::from("gamma"));
    assert!(!selection.ptr_eq(&snapshot));
    assert_eq!(snapshot.as_slice(), &[String::from("beta")]);
    assert_eq!(selection.as_slice(), &[String::from("gamma")]);

    // Single-item replace and Set shrink normalize back to Single.
    let mut from_replace = Selection::new();
    from_replace.replace(["only", "only"]);
    assert!(matches!(from_replace.repr, Repr::Single(_)));

    let mut two_items = Selection::from(vec!["left", "right"]);
    assert!(matches!(two_items.repr, Repr::Set(_)));
    assert!(two_items.remove(&"left"));
    assert!(matches!(two_items.repr, Repr::Single(_)));
    assert_eq!(two_items.as_slice(), &["right"]);
}

#[test]
fn range_boundary_mutations_and_compact_preserve_order_without_set_clones() {
    let backing = SelectionBacking::from_items(["a", "b", "c", "d", "e", "f"]);
    let mut selection = Selection::new();
    selection.set_range(&backing, 1, 3);
    assert!(selection.is_range());
    assert_eq!(selection.as_slice(), &["b", "c", "d"]);

    // Appending the immediately following backing item extends the Range in O(1).
    assert!(selection.insert("e"));
    assert!(selection.is_range());
    assert_eq!(selection.as_slice(), &["b", "c", "d", "e"]);

    // Removing head or tail items shrinks Range bounds in O(1).
    assert!(selection.remove(&"b"));
    assert!(selection.is_range());
    assert_eq!(selection.as_slice(), &["c", "d", "e"]);
    assert!(selection.remove(&"e"));
    assert!(selection.is_range());
    assert_eq!(selection.as_slice(), &["c", "d"]);

    // Trimming range boundaries via retain preserves Repr::Range and calls keep once per item.
    selection.set_range(&backing, 0, 5);
    let mut calls = 0usize;
    selection.retain(|item| {
        calls += 1;
        matches!(*item, "b" | "c" | "d")
    });
    assert_eq!(calls, 6);
    assert!(selection.is_range());
    assert_eq!(selection.as_slice(), &["b", "c", "d"]);

    // Compacting detaches SelectionBacking while preserving exact order.
    let weak_backing = std::sync::Arc::downgrade(&backing);
    drop(backing);
    assert!(weak_backing.upgrade().is_some());
    selection.compact();
    assert!(!selection.is_range());
    assert!(weak_backing.upgrade().is_none());
    assert_eq!(selection.as_slice(), &["b", "c", "d"]);
}

#[test]
fn fifty_thousand_row_range_selection_and_compaction_drop_backing() {
    use std::sync::Arc;

    const COUNT: usize = 50_000;
    let backing = SelectionBacking::from_items(
        (0..COUNT).map(|index| PathBuf::from(format!("/srv/large/item-{index:05}.dat"))),
    );
    let other_backing = SelectionBacking::from_items([PathBuf::from("/srv/other/item.dat")]);

    let mut selection = Selection::new();
    selection.set_range(&backing, 0, COUNT - 1);
    assert!(selection.is_range());
    assert_eq!(selection.len(), COUNT);
    assert_eq!(selection.range_on(&backing), Some(0..=(COUNT - 1)));
    assert_eq!(selection.range_on(&other_backing), None);

    // Narrow to two adjacent rows, then compact: backing must be released immediately.
    selection.set_range(&backing, 100, 101);
    assert!(selection.is_range());
    assert_eq!(selection.len(), 2);
    assert_eq!(Arc::strong_count(&backing), 2);

    let weak = Arc::downgrade(&backing);
    selection.compact();
    assert!(!selection.is_range());
    assert_eq!(selection.len(), 2);
    assert_eq!(
        selection.as_slice(),
        &[
            PathBuf::from("/srv/large/item-00100.dat"),
            PathBuf::from("/srv/large/item-00101.dat"),
        ]
    );
    assert_eq!(Arc::strong_count(&backing), 1);

    // Single-item range compacts to Repr::Single and also releases the backing.
    selection.set_range(&backing, 42, 42);
    assert!(selection.is_range());
    assert_eq!(Arc::strong_count(&backing), 2);
    selection.compact();
    assert!(matches!(selection.repr, Repr::Single(_)));
    assert_eq!(
        selection.as_slice(),
        &[PathBuf::from("/srv/large/item-00042.dat")]
    );
    assert_eq!(Arc::strong_count(&backing), 1);

    drop(backing);
    assert!(weak.upgrade().is_none());
}
