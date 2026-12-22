use super::PopoverRect;

#[test]
fn popover_rect_point_and_layout_clamping() {
    let pt = PopoverRect::point(120.5, 84.0);
    assert_eq!(pt.x, 120.5);
    assert_eq!(pt.y, 84.0);
    assert_eq!(pt.layout_size(), (1.0, 1.0));

    let degenerate = PopoverRect::new(10.0, 20.0, 0.0, -5.0);
    assert_eq!(degenerate.layout_size(), (1.0, 1.0));

    let wide = PopoverRect::new(10.0, 20.0, 180.0, 48.0);
    assert_eq!(wide.layout_size(), (180.0, 48.0));
}
