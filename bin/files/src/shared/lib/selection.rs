//! Copy-on-write ordered selection set with `O(1)` cloning, range slicing, and membership lookup.

use std::{borrow::Borrow, fmt, hash::Hash, ops::Index, sync::Arc};

use indexmap::{IndexSet, set::Slice as IndexSetSlice};

/// Shared ordered backing set with `O(1)` position lookup for contiguous range selections.
///
/// Items are deduplicated on construction in first-seen order so every index in `items`
/// maps 1-to-1 with its position in the backing set.
pub(crate) struct SelectionBacking<T> {
    items: IndexSet<T>,
}

impl<T> SelectionBacking<T> {
    pub(crate) fn from_items<I>(iter: I) -> Arc<Self>
    where
        I: IntoIterator<Item = T>,
        T: Eq + Hash,
    {
        let items: IndexSet<T> = iter.into_iter().collect();
        Arc::new(Self { items })
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn items(&self) -> &IndexSetSlice<T> {
        self.items.as_slice()
    }

    pub(crate) fn position<Q>(&self, value: &Q) -> Option<usize>
    where
        T: Borrow<Q> + Eq + Hash,
        Q: Hash + Eq + ?Sized,
    {
        self.items.get_index_of(value)
    }
}

impl<T: fmt::Debug> fmt::Debug for SelectionBacking<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.items.iter()).finish()
    }
}

/// Borrowed iterator over [`Selection`] items in selection order.
pub(crate) enum Iter<'a, T> {
    Slice(std::slice::Iter<'a, T>),
    Indexed(indexmap::set::Iter<'a, T>),
}

impl<T> Clone for Iter<'_, T> {
    fn clone(&self) -> Self {
        match self {
            Self::Slice(iter) => Self::Slice(iter.clone()),
            Self::Indexed(iter) => Self::Indexed(iter.clone()),
        }
    }
}

impl<'a, T> Iterator for Iter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Slice(iter) => iter.next(),
            Self::Indexed(iter) => iter.next(),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::Slice(iter) => iter.size_hint(),
            Self::Indexed(iter) => iter.size_hint(),
        }
    }
}

impl<T> DoubleEndedIterator for Iter<'_, T> {
    fn next_back(&mut self) -> Option<Self::Item> {
        match self {
            Self::Slice(iter) => iter.next_back(),
            Self::Indexed(iter) => iter.next_back(),
        }
    }
}

impl<T> ExactSizeIterator for Iter<'_, T> {
    fn len(&self) -> usize {
        match self {
            Self::Slice(iter) => iter.len(),
            Self::Indexed(iter) => iter.len(),
        }
    }
}

enum Repr<T> {
    Empty,
    Single(Arc<T>),
    /// Non-empty inclusive range `start..=end` into `backing.items` (`start <= end < backing.len()`).
    ///
    /// Models a single contiguous span, which covers `Ctrl+A` and single `Shift` range selections
    /// in `O(1)`. Non-adjacent insertions or interior removals currently materialize [`Repr::Set`];
    /// if disjoint range edits (e.g. `Ctrl+A` followed by `Ctrl+Click` deselections or additive
    /// `Ctrl` marquees) in multi-myriad directories become hot, upgrade this variant to sorted
    /// disjoint `(start, count)` runs (`SmallVec<[(usize, usize); 4]>`, Dolphin `KItemSet` style).
    Range {
        backing: Arc<SelectionBacking<T>>,
        start: usize,
        end: usize,
    },
    Set(Arc<IndexSet<T>>),
}

impl<T> Clone for Repr<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Empty => Self::Empty,
            Self::Single(item) => Self::Single(Arc::clone(item)),
            Self::Range {
                backing,
                start,
                end,
            } => Self::Range {
                backing: Arc::clone(backing),
                start: *start,
                end: *end,
            },
            Self::Set(set) => Self::Set(Arc::clone(set)),
        }
    }
}

/// Ordered selection set backed by a shared copy-on-write [`IndexSet`] or a zero-copy range slice.
///
/// Empty selections remain [`Repr::Empty`] so [`Default`] performs zero heap allocation,
/// single-item selections use [`Repr::Single`] without allocating a hash table, contiguous range
/// selections share [`SelectionBacking`] in `O(1)`, and arbitrary multi-item selections store
/// unique items once in insertion order with `O(1)` membership lookup.
pub(crate) struct Selection<T> {
    repr: Repr<T>,
}

impl<T> Selection<T> {
    pub(crate) const fn new() -> Self {
        Self { repr: Repr::Empty }
    }

    pub(crate) fn len(&self) -> usize {
        match &self.repr {
            Repr::Empty => 0,
            Repr::Single(_) => 1,
            Repr::Range { start, end, .. } => end - start + 1,
            Repr::Set(set) => set.len(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        matches!(self.repr, Repr::Empty)
    }

    #[cfg(test)]
    pub(crate) fn is_range(&self) -> bool {
        matches!(self.repr, Repr::Range { .. })
    }

    pub(crate) fn range_on(
        &self,
        target: &Arc<SelectionBacking<T>>,
    ) -> Option<std::ops::RangeInclusive<usize>> {
        match &self.repr {
            Repr::Range {
                backing,
                start,
                end,
            } if Arc::ptr_eq(backing, target) => Some(*start..=*end),
            _ => None,
        }
    }

    pub(crate) fn get(&self, index: usize) -> Option<&T> {
        match &self.repr {
            Repr::Empty => None,
            Repr::Single(item) => (index == 0).then_some(item.as_ref()),
            Repr::Range {
                backing,
                start,
                end,
            } => backing.items()[*start..=*end].get_index(index),
            Repr::Set(set) => set.get_index(index),
        }
    }

    pub(crate) fn single(&self) -> Option<&T> {
        (self.len() == 1).then(|| self.get(0)).flatten()
    }

    pub(crate) fn first(&self) -> Option<&T> {
        self.get(0)
    }

    #[cfg(test)]
    pub(crate) fn last(&self) -> Option<&T> {
        self.len().checked_sub(1).and_then(|idx| self.get(idx))
    }

    pub(crate) fn iter(&self) -> Iter<'_, T> {
        match &self.repr {
            Repr::Empty => Iter::Slice([].iter()),
            Repr::Single(item) => Iter::Slice(std::slice::from_ref(item.as_ref()).iter()),
            Repr::Range {
                backing,
                start,
                end,
            } => Iter::Indexed(backing.items()[*start..=*end].iter()),
            Repr::Set(set) => Iter::Indexed(set.iter()),
        }
    }

    pub(crate) fn contains<Q>(&self, value: &Q) -> bool
    where
        T: Borrow<Q> + Eq + Hash,
        Q: Hash + Eq + ?Sized,
    {
        match &self.repr {
            Repr::Empty => false,
            Repr::Single(item) => (**item).borrow() == value,
            Repr::Range {
                backing,
                start,
                end,
            } => backing
                .position(value)
                .is_some_and(|index| index >= *start && index <= *end),
            Repr::Set(set) => set.contains(value),
        }
    }

    pub(crate) fn to_vec(&self) -> Vec<T>
    where
        T: Clone,
    {
        self.iter().cloned().collect()
    }

    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        match (&self.repr, &other.repr) {
            (Repr::Empty, Repr::Empty) => true,
            (Repr::Single(left), Repr::Single(right)) => Arc::ptr_eq(left, right),
            (
                Repr::Range {
                    backing: left_backing,
                    start: left_start,
                    end: left_end,
                },
                Repr::Range {
                    backing: right_backing,
                    start: right_start,
                    end: right_end,
                },
            ) => {
                Arc::ptr_eq(left_backing, right_backing)
                    && left_start == right_start
                    && left_end == right_end
            }
            (Repr::Set(left), Repr::Set(right)) => Arc::ptr_eq(left, right),
            _ => false,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.repr = Repr::Empty;
    }

    /// Detach any shared [`SelectionBacking`] by materializing a range selection into its own
    /// compact representation (`Empty`, `Single`, or `Set`).
    pub(crate) fn compact(&mut self)
    where
        T: Clone + Eq + Hash,
    {
        let Repr::Range {
            backing,
            start,
            end,
        } = &self.repr
        else {
            return;
        };
        let slice = &backing.items()[*start..=*end];
        self.repr = match slice.len() {
            0 => Repr::Empty,
            1 => Repr::Single(Arc::new(slice[0].clone())),
            _ => Repr::Set(Arc::new(slice.iter().cloned().collect())),
        };
    }

    /// Select the inclusive span `start..=end` from `backing` in `O(1)` without cloning or hashing.
    pub(crate) fn set_range(
        &mut self,
        backing: &Arc<SelectionBacking<T>>,
        start: usize,
        end: usize,
    ) {
        if backing.is_empty() || start > end || end >= backing.len() {
            self.repr = Repr::Empty;
            return;
        }
        if let Repr::Range {
            backing: current,
            start: current_start,
            end: current_end,
        } = &self.repr
            && Arc::ptr_eq(current, backing)
            && *current_start == start
            && *current_end == end
        {
            return;
        }
        self.repr = Repr::Range {
            backing: Arc::clone(backing),
            start,
            end,
        };
    }

    pub(crate) fn set_single(&mut self, item: T)
    where
        T: PartialEq,
    {
        if self.single() == Some(&item) {
            return;
        }
        if let Repr::Single(arc) = &mut self.repr
            && let Some(slot) = Arc::get_mut(arc)
        {
            *slot = item;
            return;
        }
        self.repr = Repr::Single(Arc::new(item));
    }

    pub(crate) fn replace<I>(&mut self, iter: I)
    where
        I: IntoIterator<Item = T>,
        T: Clone + Eq + Hash,
    {
        let mut iter = iter.into_iter();
        let Some(first) = iter.next() else {
            self.repr = Repr::Empty;
            return;
        };
        let mut second_distinct = None;
        for candidate in &mut iter {
            if candidate != first {
                second_distinct = Some(candidate);
                break;
            }
        }
        let Some(second) = second_distinct else {
            self.set_single(first);
            return;
        };

        let (lower_rest, _) = iter.size_hint();
        let mut set = IndexSet::with_capacity(lower_rest.saturating_add(2));
        set.insert(first);
        set.insert(second);
        set.extend(iter);
        if self.len() == set.len() && self.iter().eq(set.iter()) {
            return;
        }
        self.repr = Repr::Set(Arc::new(set));
    }

    pub(crate) fn insert(&mut self, item: T) -> bool
    where
        T: Clone + Eq + Hash,
    {
        if self.contains(&item) {
            return false;
        }
        match &mut self.repr {
            Repr::Empty => {
                self.repr = Repr::Single(Arc::new(item));
            }
            Repr::Single(existing) => {
                let mut set = IndexSet::with_capacity(2);
                set.insert((**existing).clone());
                set.insert(item);
                self.repr = Repr::Set(Arc::new(set));
            }
            Repr::Range {
                backing,
                start,
                end,
            } => {
                if backing.position(&item) == Some(*end + 1) {
                    *end += 1;
                    return true;
                }
                let slice = &backing.items()[*start..=*end];
                let mut set = IndexSet::with_capacity(slice.len() + 1);
                set.extend(slice.iter().cloned());
                set.insert(item);
                self.repr = Repr::Set(Arc::new(set));
            }
            Repr::Set(arc) => {
                Arc::make_mut(arc).insert(item);
            }
        }
        true
    }

    pub(crate) fn remove<Q>(&mut self, value: &Q) -> bool
    where
        T: Borrow<Q> + Clone + Eq + Hash,
        Q: Hash + Eq + ?Sized,
    {
        match &mut self.repr {
            Repr::Empty => false,
            Repr::Single(existing) => {
                if (**existing).borrow() == value {
                    self.repr = Repr::Empty;
                    true
                } else {
                    false
                }
            }
            Repr::Range {
                backing,
                start,
                end,
            } => {
                let Some(pos) = backing.position(value) else {
                    return false;
                };
                if pos < *start || pos > *end {
                    return false;
                }
                if *start == *end {
                    self.repr = Repr::Empty;
                    return true;
                }
                if pos == *start {
                    *start += 1;
                    if *start == *end {
                        self.repr = Repr::Single(Arc::new(backing.items()[*start].clone()));
                    }
                    return true;
                }
                if pos == *end {
                    *end -= 1;
                    if *start == *end {
                        self.repr = Repr::Single(Arc::new(backing.items()[*start].clone()));
                    }
                    return true;
                }
                // Splitting an interior item out of a single-span range falls back to `Set`;
                // see `Repr::Range` doc comment on evolving to multi-segment runs if needed.
                let items = backing.items();
                let mut set = IndexSet::with_capacity(*end - *start);
                set.extend(
                    items[*start..pos]
                        .iter()
                        .chain(items[(pos + 1)..=*end].iter())
                        .cloned(),
                );
                self.repr = Repr::Set(Arc::new(set));
                true
            }
            Repr::Set(arc) => {
                if !arc.contains(value) {
                    return false;
                }
                if arc.len() == 1 {
                    self.repr = Repr::Empty;
                    return true;
                }
                if arc.len() == 2 {
                    let remaining = arc.iter().find(|item| (*item).borrow() != value).cloned();
                    self.repr = match remaining {
                        Some(item) => Repr::Single(Arc::new(item)),
                        None => Repr::Empty,
                    };
                    return true;
                }
                let set = Arc::make_mut(arc);
                set.shift_remove(value);
                if set.is_empty() {
                    self.repr = Repr::Empty;
                }
                true
            }
        }
    }

    pub(crate) fn toggle(&mut self, item: T) -> bool
    where
        T: Clone + Eq + Hash,
    {
        if self.remove(&item) {
            false
        } else {
            self.insert(item);
            true
        }
    }

    pub(crate) fn retain<F>(&mut self, mut keep: F)
    where
        F: FnMut(&T) -> bool,
        T: Clone + Eq + Hash,
    {
        match &self.repr {
            Repr::Empty => {}
            Repr::Single(item) => {
                if !keep(item.as_ref()) {
                    self.repr = Repr::Empty;
                }
            }
            Repr::Range {
                backing,
                start,
                end,
            } => {
                let slice = &backing.items()[*start..=*end];
                let Some(first_removed) = slice.iter().position(|item| !keep(item)) else {
                    return;
                };
                if first_removed > 0 {
                    let rel_end = first_removed - 1;
                    let mut tail = slice[(first_removed + 1)..].iter();
                    let Some(after_hole) = tail.find(|item| keep(item)) else {
                        self.repr = if rel_end == 0 {
                            Repr::Single(Arc::new(slice[0].clone()))
                        } else {
                            Repr::Range {
                                backing: Arc::clone(backing),
                                start: *start,
                                end: *start + rel_end,
                            }
                        };
                        return;
                    };
                    let mut set = IndexSet::with_capacity(slice.len() - 1);
                    set.extend(slice[..first_removed].iter().cloned());
                    set.insert(after_hole.clone());
                    for item in tail {
                        if keep(item) {
                            set.insert(item.clone());
                        }
                    }
                    self.repr = Repr::Set(Arc::new(set));
                } else {
                    let mut idx = 1usize;
                    while idx < slice.len() && !keep(&slice[idx]) {
                        idx += 1;
                    }
                    if idx >= slice.len() {
                        self.repr = Repr::Empty;
                        return;
                    }
                    let rel_start = idx;
                    let mut rel_end = idx;
                    idx += 1;
                    while idx < slice.len() && keep(&slice[idx]) {
                        rel_end = idx;
                        idx += 1;
                    }
                    if idx >= slice.len() {
                        self.repr = if rel_start == rel_end {
                            Repr::Single(Arc::new(slice[rel_start].clone()))
                        } else {
                            Repr::Range {
                                backing: Arc::clone(backing),
                                start: *start + rel_start,
                                end: *start + rel_end,
                            }
                        };
                        return;
                    }
                    let mut tail = slice[(idx + 1)..].iter();
                    let Some(after_hole) = tail.find(|item| keep(item)) else {
                        self.repr = if rel_start == rel_end {
                            Repr::Single(Arc::new(slice[rel_start].clone()))
                        } else {
                            Repr::Range {
                                backing: Arc::clone(backing),
                                start: *start + rel_start,
                                end: *start + rel_end,
                            }
                        };
                        return;
                    };
                    let mut set = IndexSet::with_capacity(slice.len() - rel_start);
                    set.extend(slice[rel_start..=rel_end].iter().cloned());
                    set.insert(after_hole.clone());
                    for item in tail {
                        if keep(item) {
                            set.insert(item.clone());
                        }
                    }
                    self.repr = Repr::Set(Arc::new(set));
                }
            }
            Repr::Set(arc) => {
                // Avoid cloning or mutating the shared allocation when every element stays selected.
                let Some(first_removed) = arc.iter().position(|item| !keep(item)) else {
                    return;
                };
                let Repr::Set(arc) = &mut self.repr else {
                    return;
                };
                if let Some(set) = Arc::get_mut(arc) {
                    let mut idx = 0usize;
                    set.retain(|item| {
                        let current = idx;
                        idx += 1;
                        if current < first_removed {
                            true
                        } else if current == first_removed {
                            false
                        } else {
                            keep(item)
                        }
                    });
                    if set.is_empty() {
                        self.repr = Repr::Empty;
                    } else if set.len() == 1
                        && let Some(only) = set.pop()
                    {
                        self.repr = Repr::Single(Arc::new(only));
                    }
                } else {
                    let mut set = IndexSet::with_capacity(arc.len() - 1);
                    set.extend(arc.as_slice()[..first_removed].iter().cloned());
                    for item in &arc.as_slice()[(first_removed + 1)..] {
                        if keep(item) {
                            set.insert(item.clone());
                        }
                    }
                    self.repr = match set.len() {
                        0 => Repr::Empty,
                        1 => Repr::Single(Arc::new(set.pop().expect("single retained item"))),
                        _ => Repr::Set(Arc::new(set)),
                    };
                }
            }
        }
    }
}

impl<T> Clone for Selection<T> {
    fn clone(&self) -> Self {
        Self {
            repr: self.repr.clone(),
        }
    }
}

impl<T> Default for Selection<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: fmt::Debug> fmt::Debug for Selection<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<T: PartialEq> PartialEq for Selection<T> {
    fn eq(&self, other: &Self) -> bool {
        if self.ptr_eq(other) {
            return true;
        }
        if let (
            Repr::Range {
                backing: left_backing,
                start: left_start,
                end: left_end,
            },
            Repr::Range {
                backing: right_backing,
                start: right_start,
                end: right_end,
            },
        ) = (&self.repr, &other.repr)
            && Arc::ptr_eq(left_backing, right_backing)
        {
            return left_start == right_start && left_end == right_end;
        }
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl<T: Eq> Eq for Selection<T> {}

impl<T: PartialEq> PartialEq<Vec<T>> for Selection<T> {
    fn eq(&self, other: &Vec<T>) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl<T: PartialEq> PartialEq<Selection<T>> for Vec<T> {
    fn eq(&self, other: &Selection<T>) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl<T: PartialEq> PartialEq<[T]> for Selection<T> {
    fn eq(&self, other: &[T]) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl<T: PartialEq> PartialEq<&[T]> for Selection<T> {
    fn eq(&self, other: &&[T]) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl<T: PartialEq, const N: usize> PartialEq<[T; N]> for Selection<T> {
    fn eq(&self, other: &[T; N]) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl<T: PartialEq, const N: usize> PartialEq<&[T; N]> for Selection<T> {
    fn eq(&self, other: &&[T; N]) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl<T> Index<usize> for Selection<T> {
    type Output = T;

    fn index(&self, index: usize) -> &Self::Output {
        self.get(index).expect("selection index out of bounds")
    }
}

impl<'a, T> IntoIterator for &'a Selection<T> {
    type Item = &'a T;
    type IntoIter = Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T: Clone> IntoIterator for Selection<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        match self.repr {
            Repr::Empty => Vec::new().into_iter(),
            Repr::Single(arc) => {
                vec![Arc::try_unwrap(arc).unwrap_or_else(|arc| (*arc).clone())].into_iter()
            }
            Repr::Range {
                backing,
                start,
                end,
            } => backing.items()[start..=end]
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .into_iter(),
            Repr::Set(arc) => match Arc::try_unwrap(arc) {
                Ok(set) => set.into_iter().collect::<Vec<_>>().into_iter(),
                Err(arc) => arc.iter().cloned().collect::<Vec<_>>().into_iter(),
            },
        }
    }
}

impl<T: Clone + Eq + Hash> FromIterator<T> for Selection<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut selection = Self::new();
        selection.replace(iter);
        selection
    }
}

impl<T: Clone + Eq + Hash> From<Vec<T>> for Selection<T> {
    fn from(items: Vec<T>) -> Self {
        items.into_iter().collect()
    }
}

#[cfg(test)]
mod tests;
