use zgui::geom::{Css, CssPx, Edges, Point, Rect, Size};

use super::{
    EDGE_INSET, EDGE_MARGIN, HintPlacement, LABEL_GAP, LABEL_LINE_HEIGHT, LABEL_PADDING_X,
    LABEL_PADDING_Y, LABEL_SEPARATION, LABEL_TEXT_SIZE, TRAILING_INSET,
};
use crate::app::Gds;

const MAX_ROWS: usize = 8;
const NUDGES: [f32; 9] = [0.0, 2.0, -2.0, 4.0, -4.0, 6.0, -6.0, 8.0, -8.0];
const CHAR_WIDTH_FACTOR: f32 = 0.62;

/// Measured or estimated slot awaiting collision-free placement inside `content`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LabelSlot {
    pub anchor: Rect<CssPx, Css>,
    pub size: Size<CssPx, Css>,
    pub placement: HintPlacement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Below,
    Above,
}

fn rect_center_x(r: Rect<CssPx, Css>) -> f32 {
    r.left().0 + r.width().0 * 0.5
}

fn rect_center_y(r: Rect<CssPx, Css>) -> f32 {
    r.top().0 + r.height().0 * 0.5
}

pub(super) fn rects_intersect(a: Rect<CssPx, Css>, b: Rect<CssPx, Css>) -> bool {
    a.intersects(b)
}

fn free(origin: Point<CssPx, Css>, size: Size<CssPx, Css>, placed: &[Rect<CssPx, Css>]) -> bool {
    let dilated = Rect::new(origin, size).outset(Edges::uniform(CssPx(LABEL_SEPARATION)));
    placed.iter().all(|existing| !dilated.intersects(*existing))
}

fn clamp_axis(origin: f32, length: f32, start: f32, end: f32) -> f32 {
    origin.clamp(
        start + EDGE_MARGIN,
        (end - EDGE_MARGIN - length).max(start + EDGE_MARGIN),
    )
}

fn fits(left: f32, width: f32, content: Rect<CssPx, Css>) -> bool {
    left >= content.left().0 + EDGE_MARGIN && left + width <= content.right().0 - EDGE_MARGIN
}

fn shifted_columns(preferred: f32, slot: LabelSlot, content: Rect<CssPx, Css>) -> Vec<f32> {
    let mut columns: Vec<f32> = NUDGES
        .into_iter()
        .map(|nudge| preferred + nudge)
        .filter(|left| fits(*left, slot.size.width.0, content))
        .collect();
    if columns.is_empty() {
        columns.push(clamp_axis(
            preferred,
            slot.size.width.0,
            content.left().0,
            content.right().0,
        ));
    }
    columns
}

fn corner_origins(slot: LabelSlot, content: Rect<CssPx, Css>) -> Vec<Point<CssPx, Css>> {
    let top = clamp_axis(
        slot.anchor.top().0 + EDGE_INSET,
        slot.size.height.0,
        content.top().0,
        content.bottom().0,
    );
    let preferred = slot.anchor.right().0 - EDGE_INSET - slot.size.width.0;
    shifted_columns(preferred, slot, content)
        .into_iter()
        .map(|left| Point::new(CssPx(left), CssPx(top)))
        .collect()
}

fn trailing_origin(slot: LabelSlot, content: Rect<CssPx, Css>) -> Option<Point<CssPx, Css>> {
    if slot.anchor.size.width.0 < slot.size.width.0 + TRAILING_INSET * 2.0
        || slot.anchor.size.height.0 < slot.size.height.0
    {
        return None;
    }
    Some(Point::new(
        CssPx(clamp_axis(
            slot.anchor.right().0 - TRAILING_INSET - slot.size.width.0,
            slot.size.width.0,
            content.left().0,
            content.right().0,
        )),
        CssPx(clamp_axis(
            rect_center_y(slot.anchor) - slot.size.height.0 * 0.5,
            slot.size.height.0,
            content.top().0,
            content.bottom().0,
        )),
    ))
}

fn trailing_before_origins(
    slot: LabelSlot,
    content: Rect<CssPx, Css>,
    reserved: f32,
) -> Vec<Point<CssPx, Css>> {
    if slot.anchor.size.height.0 < slot.size.height.0 {
        return Vec::new();
    }
    let step = slot.size.width.0 + LABEL_SEPARATION;
    let top = clamp_axis(
        rect_center_y(slot.anchor) - slot.size.height.0 * 0.5,
        slot.size.height.0,
        content.top().0,
        content.bottom().0,
    );
    let mut origins = Vec::new();
    let mut left = slot.anchor.right().0 - reserved - slot.size.width.0;
    while left >= slot.anchor.left().0 && fits(left, slot.size.width.0, content) {
        origins.push(Point::new(CssPx(left), CssPx(top)));
        left -= step;
    }
    origins
}

fn bottom_leading_origins(slot: LabelSlot, content: Rect<CssPx, Css>) -> Vec<Point<CssPx, Css>> {
    let top = clamp_axis(
        slot.anchor.bottom().0 - EDGE_INSET - slot.size.height.0,
        slot.size.height.0,
        content.top().0,
        content.bottom().0,
    );
    let preferred = slot.anchor.left().0 + EDGE_INSET;
    let mut columns: Vec<f32> = NUDGES
        .into_iter()
        .filter(|nudge| *nudge >= 0.0)
        .map(|nudge| preferred + nudge)
        .filter(|left| fits(*left, slot.size.width.0, content))
        .collect();
    if columns.is_empty() {
        columns.push(clamp_axis(
            preferred,
            slot.size.width.0,
            content.left().0,
            content.right().0,
        ));
    }
    columns
        .into_iter()
        .map(|left| Point::new(CssPx(left), CssPx(top)))
        .collect()
}

fn edge_top(slot: LabelSlot, content: Rect<CssPx, Css>, side: Side, row: usize) -> Option<f32> {
    let height = slot.size.height.0;
    let step = height + LABEL_SEPARATION;
    let top = match side {
        Side::Below if row == 0 => slot.anchor.bottom().0 - height * 0.5,
        Side::Below => slot.anchor.bottom().0 + height * 0.5 + LABEL_GAP + step * (row - 1) as f32,
        Side::Above if row == 0 => slot.anchor.top().0 - height * 0.5,
        Side::Above => {
            slot.anchor.top().0 - height * 0.5 - LABEL_GAP - height - step * (row - 1) as f32
        }
    };
    (top >= content.top().0 + EDGE_MARGIN && top + height <= content.bottom().0 - EDGE_MARGIN)
        .then_some(top)
}

fn edge_columns(slot: LabelSlot, content: Rect<CssPx, Css>) -> Vec<f32> {
    shifted_columns(
        slot.anchor.right().0 - EDGE_INSET - slot.size.width.0,
        slot,
        content,
    )
}

pub(super) fn candidates(slot: LabelSlot, content: Rect<CssPx, Css>) -> Vec<Point<CssPx, Css>> {
    let mut list = match slot.placement {
        HintPlacement::Corner => corner_origins(slot, content),
        HintPlacement::Trailing => trailing_origin(slot, content).into_iter().collect(),
        HintPlacement::TrailingBefore(reserved) => trailing_before_origins(slot, content, reserved),
        HintPlacement::BottomLeadingCorner => bottom_leading_origins(slot, content),
    };
    for side in [Side::Below, Side::Above] {
        for row in 0..MAX_ROWS {
            let Some(top) = edge_top(slot, content, side, row) else {
                break;
            };
            list.extend(
                edge_columns(slot, content)
                    .into_iter()
                    .map(|left| Point::new(CssPx(left), CssPx(top))),
            );
        }
    }
    list
}

fn overflow_origin(
    slot: LabelSlot,
    content: Rect<CssPx, Css>,
    placed: &[Rect<CssPx, Css>],
) -> Point<CssPx, Css> {
    let left = content.left().0 + EDGE_MARGIN;
    let right = content.right().0 - EDGE_MARGIN;
    let top = content.top().0 + EDGE_MARGIN;
    let bottom = content.bottom().0 - EDGE_MARGIN;
    let step_x = (slot.size.width.0 + LABEL_SEPARATION).max(1.0);
    let step_y = (slot.size.height.0 + LABEL_SEPARATION).max(1.0);
    let mut y = top;
    while y + slot.size.height.0 <= bottom {
        let mut x = left;
        while x + slot.size.width.0 <= right {
            let origin = Point::new(CssPx(x), CssPx(y));
            if free(origin, slot.size, placed) {
                return origin;
            }
            x += step_x;
        }
        y += step_y;
    }
    Point::new(
        CssPx(clamp_axis(
            rect_center_x(slot.anchor) - slot.size.width.0 * 0.5,
            slot.size.width.0,
            content.left().0,
            content.right().0,
        )),
        CssPx(clamp_axis(
            slot.anchor.bottom().0 + LABEL_GAP,
            slot.size.height.0,
            content.top().0,
            content.bottom().0,
        )),
    )
}

/// Places ordered `slots` inside `content` without overlap.
#[must_use]
pub(super) fn place_labels(
    slots: &[LabelSlot],
    content: Rect<CssPx, Css>,
) -> Vec<Point<CssPx, Css>> {
    let mut placed: Vec<Rect<CssPx, Css>> = Vec::with_capacity(slots.len());
    let mut origins = Vec::with_capacity(slots.len());
    for &slot in slots {
        let origin = candidates(slot, content)
            .into_iter()
            .find(|origin| free(*origin, slot.size, &placed))
            .unwrap_or_else(|| overflow_origin(slot, content, &placed));
        placed.push(Rect::new(origin, slot.size));
        origins.push(origin);
    }
    origins
}

fn typography_scale_untracked() -> f32 {
    Gds::try_current().map_or(1.0, |gds| {
        gds.appearance().typography().scaled_untracked(1.0)
    })
}

pub(super) fn estimated_badge_size(label: &str) -> Size<CssPx, Css> {
    let scale = typography_scale_untracked();
    let text_px = LABEL_TEXT_SIZE * scale;
    let chars = label.chars().count().max(1) as f32;
    let width = (chars * text_px * CHAR_WIDTH_FACTOR + LABEL_PADDING_X * 2.0 + 2.0).ceil();
    let height = (text_px * LABEL_LINE_HEIGHT + LABEL_PADDING_Y * 2.0 + 2.0).ceil();
    Size::new(CssPx(width.max(14.0)), CssPx(height.max(14.0)))
}
