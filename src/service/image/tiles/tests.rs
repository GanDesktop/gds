use super::*;

#[test]
fn compute_tiles_partitions_canvas_cleanly_and_handles_empty_edges() {
    assert!(compute_tiles(0, 100, 64).is_empty());

    let single = compute_tiles(100, 80, 128);
    assert_eq!(single, vec![PixelRect::new(0, 0, 100, 80)]);

    let multi = compute_tiles(10, 7, 4);
    assert_eq!(multi.len(), 6);
    assert_eq!(multi[0], PixelRect::new(0, 0, 4, 4));
    assert_eq!(multi[2], PixelRect::new(8, 0, 2, 4));
    assert_eq!(multi[5], PixelRect::new(8, 4, 2, 3));
}
