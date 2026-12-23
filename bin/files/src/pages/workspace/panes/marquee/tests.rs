use std::path::PathBuf;

use crate::{
    entities::{
        file::directory::{Entry, EntryDetails, EntryKind},
        location::{Location, places::Places},
    },
    pages::workspace::{
        projection::geometry::Grid,
        state::model::{Row, Tab, take_row_key_calls},
    },
    shared::lib::selection::{Selection, SelectionBacking},
};

use super::{ContentRect, MarqueeMode, apply_grid_marquee_to_tab, apply_list_marquee_to_tab};

fn make_tab(count: usize) -> Tab {
    let dir = PathBuf::from("/tmp/files-marquee-fixture");
    let places = Places::default();
    let mut tab = Tab::new(1, Location::from(dir.as_path()), &places, false);
    tab.rows = (0..count)
        .map(|index| {
            let name = format!("file-{index:05}.txt");
            Row::File(Entry::new(
                dir.join(&name),
                name.into(),
                EntryKind::File,
                Some(index as u64),
                None,
                EntryDetails::default(),
            ))
        })
        .collect();
    tab.backing = SelectionBacking::from_items(tab.rows.iter().map(Row::key));
    tab
}

#[test]
fn list_marquee_replace_keeps_o1_range_with_zero_row_key_calls_on_50k_rows() {
    const COUNT: usize = 50_000;
    const ROW_H: f32 = 32.0;

    let mut tab = make_tab(COUNT);
    let baseline = Selection::new();
    let _ = take_row_key_calls();

    apply_list_marquee_to_tab(
        &mut tab,
        ContentRect {
            x0: 4.0,
            y0: 100.0 * ROW_H,
            x1: 240.0,
            y1: 25_100.0 * ROW_H,
        },
        ROW_H,
        &baseline,
        MarqueeMode::Replace,
    );
    assert_eq!(
        take_row_key_calls(),
        0,
        "list marquee replace must not call Row::key"
    );
    {
        let view = tab.navigation.view();
        assert!(view.selection.is_range());
        assert_eq!(view.selection.len(), 25_000);
        assert_eq!(view.anchor.as_ref(), Some(&tab.backing.items()[100]));
        assert_eq!(view.cursor.as_ref(), Some(&tab.backing.items()[25_099]));
    }

    // Subsequent drag move updates the range in O(1) without calling Row::key.
    apply_list_marquee_to_tab(
        &mut tab,
        ContentRect {
            x0: 4.0,
            y0: 5_000.0 * ROW_H,
            x1: 240.0,
            y1: 45_000.0 * ROW_H,
        },
        ROW_H,
        &baseline,
        MarqueeMode::Replace,
    );
    assert_eq!(take_row_key_calls(), 0);
    {
        let view = tab.navigation.view();
        assert!(view.selection.is_range());
        assert_eq!(view.selection.len(), 40_000);
        assert_eq!(view.cursor.as_ref(), Some(&tab.backing.items()[44_999]));
    }

    // Dragging out of bounds clears the selection cleanly.
    apply_list_marquee_to_tab(
        &mut tab,
        ContentRect {
            x0: 0.0,
            y0: -20.0,
            x1: 100.0,
            y1: -1.0,
        },
        ROW_H,
        &baseline,
        MarqueeMode::Replace,
    );
    assert_eq!(take_row_key_calls(), 0);
    assert!(tab.navigation.view().selection.is_empty());
}

#[test]
fn list_marquee_additive_and_toggle_slice_backing_with_zero_row_key_calls() {
    const ROW_H: f32 = 32.0;

    let mut tab = make_tab(200);
    let keys: Vec<_> = tab.backing.items().iter().cloned().collect();
    let _ = take_row_key_calls();

    // Empty baseline under Shift or Ctrl stays an O(1) range.
    let empty = Selection::new();
    apply_list_marquee_to_tab(
        &mut tab,
        ContentRect {
            x0: 0.0,
            y0: 10.0 * ROW_H,
            x1: 120.0,
            y1: 50.0 * ROW_H,
        },
        ROW_H,
        &empty,
        MarqueeMode::Toggle,
    );
    assert_eq!(take_row_key_calls(), 0);
    assert!(tab.navigation.view().selection.is_range());
    assert_eq!(tab.navigation.view().selection.len(), 40);

    // Additive merge with baseline [1, 5] over [3..7) -> [1, 5, 3, 4, 6].
    let mut baseline = Selection::new();
    baseline.replace([keys[1].clone(), keys[5].clone()]);
    apply_list_marquee_to_tab(
        &mut tab,
        ContentRect {
            x0: 0.0,
            y0: 3.0 * ROW_H,
            x1: 120.0,
            y1: 7.0 * ROW_H,
        },
        ROW_H,
        &baseline,
        MarqueeMode::Additive,
    );
    assert_eq!(take_row_key_calls(), 0);
    assert_eq!(
        tab.navigation.view().selection,
        &[
            keys[1].clone(),
            keys[5].clone(),
            keys[3].clone(),
            keys[4].clone(),
            keys[6].clone(),
        ]
    );

    // Toggle symmetric difference with baseline [1, 4, 5] over [3..7) -> [1, 3, 6].
    let mut toggle_base = Selection::new();
    toggle_base.replace([keys[1].clone(), keys[4].clone(), keys[5].clone()]);
    apply_list_marquee_to_tab(
        &mut tab,
        ContentRect {
            x0: 0.0,
            y0: 3.0 * ROW_H,
            x1: 120.0,
            y1: 7.0 * ROW_H,
        },
        ROW_H,
        &toggle_base,
        MarqueeMode::Toggle,
    );
    assert_eq!(take_row_key_calls(), 0);
    assert_eq!(
        tab.navigation.view().selection,
        &[keys[1].clone(), keys[3].clone(), keys[6].clone()]
    );
}

#[test]
fn grid_marquee_uses_backing_without_row_key_calls_and_preserves_contiguous_range() {
    let mut tab = make_tab(12);
    let keys: Vec<_> = tab.backing.items().iter().cloned().collect();
    let grid = Grid::new(480.0, 1.0);
    assert!(grid.columns >= 2);
    let baseline = Selection::new();
    let _ = take_row_key_calls();

    // Selecting an entire first row yields a contiguous range in O(1) without Row::key.
    let first_tile = grid.tile(0, 1.0);
    let row_end_tile = grid.tile(grid.columns - 1, 1.0);
    apply_grid_marquee_to_tab(
        &mut tab,
        ContentRect {
            x0: first_tile.x + 1.0,
            y0: first_tile.y + 1.0,
            x1: row_end_tile.x + row_end_tile.width - 1.0,
            y1: first_tile.y + first_tile.height - 1.0,
        },
        grid,
        1.0,
        &baseline,
        MarqueeMode::Replace,
    );
    assert_eq!(take_row_key_calls(), 0);
    assert!(tab.navigation.view().selection.is_range());
    assert_eq!(tab.navigation.view().selection.len(), grid.columns);

    // Selecting only column 0 across two rows is non-contiguous and still performs zero Row::key calls.
    let second_row_col0 = grid.tile(grid.columns, 1.0);
    apply_grid_marquee_to_tab(
        &mut tab,
        ContentRect {
            x0: first_tile.x + 1.0,
            y0: first_tile.y + 1.0,
            x1: first_tile.x + first_tile.width - 1.0,
            y1: second_row_col0.y + second_row_col0.height - 1.0,
        },
        grid,
        1.0,
        &baseline,
        MarqueeMode::Replace,
    );
    assert_eq!(take_row_key_calls(), 0);
    assert_eq!(
        tab.navigation.view().selection,
        &[keys[0].clone(), keys[grid.columns].clone()]
    );
}
