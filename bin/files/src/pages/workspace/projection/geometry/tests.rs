use super::{GRID_GAP, GRID_PADDING, Grid, SCROLLBAR_LANE, TABLE_INSET};

#[test]
fn grid_geometry_fits_available_viewport_and_aligns_first_tile_at_padding() {
    let content_width = 1018.0;
    let grid = Grid::new(content_width, 1.0);
    assert!(grid.columns >= 1);
    let available = content_width - TABLE_INSET * 2.0 - GRID_PADDING * 2.0 - SCROLLBAR_LANE;
    let occupied = grid.columns as f32 * grid.width + (grid.columns - 1) as f32 * GRID_GAP;
    assert!((occupied - available).abs() < 1e-3);

    let first = grid.tile(0, 1.0);
    assert!((first.x - GRID_PADDING).abs() < 1e-3);
    assert!((first.y - GRID_PADDING).abs() < 1e-3);
}
