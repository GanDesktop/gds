use super::*;

#[test]
fn places_unobstructed_quick_peek_to_the_right_of_anchor() {
    let viewport = Rect::new(0.0, 0.0, 1240.0, 760.0);
    let anchor = Rect::new(300.0, 200.0, 160.0, 48.0);
    let placed = place_popup(
        viewport,
        anchor,
        Size::new(280.0, 200.0),
        PositionerSpec::quick_peek(),
    );
    assert_eq!(placed.rect, Rect::new(468.0, 200.0, 280.0, 200.0));
    assert!(!placed.flipped_x && !placed.flipped_y && !placed.slid_x && !placed.slid_y);
}

#[test]
fn flips_horizontally_when_anchor_is_near_right_edge_and_left_edge() {
    let viewport = Rect::new(0.0, 0.0, 1240.0, 760.0);
    // Near right edge -> flips to left side of anchor!
    let right_anchor = Rect::new(1050.0, 200.0, 160.0, 48.0);
    let placed_r = place_popup(
        viewport,
        right_anchor,
        Size::new(280.0, 200.0),
        PositionerSpec::quick_peek(),
    );
    assert!(placed_r.flipped_x);
    assert_eq!(placed_r.rect.x, 1050.0 - 8.0 - 280.0);
    assert!(placed_r.rect.right() <= viewport.right() - 8.0);

    // Explicitly anchored to the left edge with Left gravity -> flips right into viewport!
    let left_spec = PositionerSpec {
        anchor: PositionerAnchor::TopLeft,
        gravity: PositionerGravity::BottomLeft,
        offset_x: -8.0,
        offset_y: 0.0,
        ..PositionerSpec::quick_peek()
    };
    let left_anchor = Rect::new(20.0, 200.0, 140.0, 48.0);
    let placed_l = place_popup(viewport, left_anchor, Size::new(280.0, 200.0), left_spec);
    assert!(placed_l.flipped_x);
    assert!(placed_l.rect.x >= viewport.x + 8.0);
}

#[test]
fn flips_vertically_on_bottom_edge_and_top_edge_and_slides_or_resizes_tall_popups() {
    let viewport = Rect::new(0.0, 0.0, 860.0, 700.0);

    // Bottom edge dropdown flips upward above anchor!
    let bottom_anchor = Rect::new(100.0, 620.0, 120.0, 32.0);
    let placed_b = place_popup(
        viewport,
        bottom_anchor,
        Size::new(240.0, 220.0),
        PositionerSpec::below_anchor(),
    );
    assert!(placed_b.flipped_y);
    assert!(placed_b.rect.bottom() <= bottom_anchor.y);
    assert!(placed_b.rect.y >= viewport.y + 8.0);

    // Top edge upward-gravity popover flips downward into viewport!
    let top_spec = PositionerSpec {
        anchor: PositionerAnchor::TopLeft,
        gravity: PositionerGravity::TopRight,
        offset_y: -4.0,
        ..PositionerSpec::below_anchor()
    };
    let top_anchor = Rect::new(100.0, 20.0, 120.0, 32.0);
    let placed_t = place_popup(viewport, top_anchor, Size::new(240.0, 220.0), top_spec);
    assert!(placed_t.flipped_y);
    assert!(placed_t.rect.y >= top_anchor.bottom());

    // Oversized height on a short Micro viewport triggers resize_y without clipping!
    let short_view = Rect::new(0.0, 0.0, 520.0, 360.0);
    let mid_anchor = Rect::new(40.0, 120.0, 120.0, 40.0);
    let tall = place_popup(
        short_view,
        mid_anchor,
        Size::new(260.0, 480.0),
        PositionerSpec::quick_peek(),
    );
    assert!(tall.resized_y);
    assert!(tall.rect.y >= short_view.y + 8.0);
    assert!(tall.rect.bottom() <= short_view.bottom() - 8.0);
}
