//! Tile geometry slicer for oversized images and long scrolling screenshots.

#[cfg(test)]
mod tests;

use super::PixelRect;

/// Computes the minimal non-overlapping tile partition covering `[0..width, 0..height]` where no
/// tile exceeds `max_tile_edge` on either axis.
#[must_use]
pub fn compute_tiles(width: u32, height: u32, max_tile_edge: u32) -> Vec<PixelRect> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let edge = max_tile_edge.max(1);
    let cols = width.div_ceil(edge);
    let rows = height.div_ceil(edge);
    let mut tiles =
        Vec::with_capacity((cols as usize).saturating_mul(rows as usize).min(1_048_576));
    for row in 0..rows {
        let y = row * edge;
        let h = (height - y).min(edge);
        for col in 0..cols {
            let x = col * edge;
            let w = (width - x).min(edge);
            tiles.push(PixelRect::new(x, y, w, h));
        }
    }
    tiles
}
