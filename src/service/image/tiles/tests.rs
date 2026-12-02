use super::*;

#[test]
fn tile_grid_partitions_canvas_cleanly_and_handles_empty_edges() {
    let empty = TileGrid::compute(0, 100, 64);
    assert_eq!(empty.cols, 0);
    assert_eq!(empty.rows, 0);
    assert!(empty.tiles.is_empty());
    assert!(!empty.needs_tiling());

    let single = TileGrid::compute(100, 80, 128);
    assert_eq!(single.cols, 1);
    assert_eq!(single.rows, 1);
    assert!(!single.needs_tiling());
    assert_eq!(
        single.tiles[0],
        TileSpec {
            col: 0,
            row: 0,
            x: 0,
            y: 0,
            width: 100,
            height: 80,
        }
    );

    let multi = TileGrid::compute(10, 7, 4);
    assert_eq!(multi.cols, 3);
    assert_eq!(multi.rows, 2);
    assert!(multi.needs_tiling());
    assert_eq!(multi.tiles.len(), 6);
    assert_eq!(
        multi.tiles[0],
        TileSpec {
            col: 0,
            row: 0,
            x: 0,
            y: 0,
            width: 4,
            height: 4
        }
    );
    assert_eq!(
        multi.tiles[2],
        TileSpec {
            col: 2,
            row: 0,
            x: 8,
            y: 0,
            width: 2,
            height: 4
        }
    );
    assert_eq!(
        multi.tiles[5],
        TileSpec {
            col: 2,
            row: 1,
            x: 8,
            y: 4,
            width: 2,
            height: 3
        }
    );
}
