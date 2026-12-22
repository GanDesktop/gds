//! Pure geometric Wayland `xdg_positioner` placement solver (§5.2).
//!
//! Resolves popup placement against a viewport rectangle using the `xdg-shell` protocol's anchor,
//! gravity, offset, and `constraint_adjustment` precedence (`flip` -> `slide` -> `resize`) so
//! quick-peek popovers and date pickers never clip off tiling Wayland outputs.
#[cfg(test)]
mod tests;

/// Axis-aligned rectangle in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    #[must_use]
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    #[must_use]
    pub fn right(self) -> f32 {
        self.x + self.width
    }

    #[must_use]
    pub fn bottom(self) -> f32 {
        self.y + self.height
    }
}

/// 2D size in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

impl Size {
    #[must_use]
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

/// Edge or corner of the anchor rectangle where the popup attaches (`xdg_positioner::anchor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PositionerAnchor {
    #[default]
    None,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    BottomLeft,
    TopRight,
    BottomRight,
}

/// Direction the popup grows away from the anchor point (`xdg_positioner::gravity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PositionerGravity {
    #[default]
    None,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    BottomLeft,
    TopRight,
    BottomRight,
}

/// Wayland `xdg_positioner::constraint_adjustment` flags applied in `flip -> slide -> resize` order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ConstraintAdjustment {
    pub flip_x: bool,
    pub flip_y: bool,
    pub slide_x: bool,
    pub slide_y: bool,
    pub resize_x: bool,
    pub resize_y: bool,
}

impl ConstraintAdjustment {
    pub const NONE: Self = Self {
        flip_x: false,
        flip_y: false,
        slide_x: false,
        slide_y: false,
        resize_x: false,
        resize_y: false,
    };

    pub const ALL: Self = Self {
        flip_x: true,
        flip_y: true,
        slide_x: true,
        slide_y: true,
        resize_x: true,
        resize_y: true,
    };

    /// Standard non-modal popover adjustment: flip horizontally/vertically, slide into bounds,
    /// and shrink height if the viewport is shorter than the popover.
    pub const POPOVER_DEFAULT: Self = Self {
        flip_x: true,
        flip_y: true,
        slide_x: true,
        slide_y: true,
        resize_x: false,
        resize_y: true,
    };
}

/// Placement specification matching `xdg_positioner` state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PositionerSpec {
    pub anchor: PositionerAnchor,
    pub gravity: PositionerGravity,
    pub offset_x: f32,
    pub offset_y: f32,
    /// Minimum inset maintained from every viewport edge.
    pub margin: f32,
    /// Minimum dimensions respected during `resize_x` / `resize_y`.
    pub min_size: Size,
    pub constraint_adjustment: ConstraintAdjustment,
}

impl Default for PositionerSpec {
    fn default() -> Self {
        Self::quick_peek()
    }
}

impl PositionerSpec {
    /// Quick-peek card beside a timeline block or month pill (flips left when near right edge).
    #[must_use]
    pub const fn quick_peek() -> Self {
        Self {
            anchor: PositionerAnchor::TopRight,
            gravity: PositionerGravity::BottomRight,
            offset_x: 8.0,
            offset_y: 0.0,
            margin: 8.0,
            min_size: Size::new(220.0, 140.0),
            constraint_adjustment: ConstraintAdjustment::POPOVER_DEFAULT,
        }
    }

    /// Dropdown / date picker anchored below a toolbar button or day cell.
    #[must_use]
    pub const fn below_anchor() -> Self {
        Self {
            anchor: PositionerAnchor::BottomLeft,
            gravity: PositionerGravity::BottomRight,
            offset_x: 0.0,
            offset_y: 4.0,
            margin: 8.0,
            min_size: Size::new(180.0, 120.0),
            constraint_adjustment: ConstraintAdjustment::POPOVER_DEFAULT,
        }
    }
}

/// Solved popup geometry and which constraint adjustments activated.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedPopup {
    pub rect: Rect,
    pub flipped_x: bool,
    pub flipped_y: bool,
    pub slid_x: bool,
    pub slid_y: bool,
    pub resized_x: bool,
    pub resized_y: bool,
}

#[derive(Clone, Copy)]
enum AxisSide {
    Start,
    Center,
    End,
}

impl AxisSide {
    fn flip(self) -> Self {
        match self {
            Self::Start => Self::End,
            Self::Center => Self::Center,
            Self::End => Self::Start,
        }
    }
}

/// Places a popup of `popup_size` relative to `anchor` inside `viewport` following
/// `xdg_positioner` `flip -> slide -> resize` precedence on both axes.
#[must_use]
pub fn place_popup(
    viewport: Rect,
    anchor: Rect,
    popup_size: Size,
    spec: PositionerSpec,
) -> PlacedPopup {
    let margin = spec.margin.max(0.0);
    let (ax, ay) = anchor_axes(spec.anchor);
    let (gx, gy) = gravity_axes(spec.gravity);

    let x_solved = solve_axis(AxisInput {
        view_start: viewport.x + margin,
        view_end: (viewport.right() - margin).max(viewport.x + margin),
        anchor_start: anchor.x,
        anchor_size: anchor.width,
        popup_size: popup_size.width.max(0.0),
        min_size: spec.min_size.width.max(0.0),
        anchor_side: ax,
        gravity_side: gx,
        offset: spec.offset_x,
        allow_flip: spec.constraint_adjustment.flip_x,
        allow_slide: spec.constraint_adjustment.slide_x,
        allow_resize: spec.constraint_adjustment.resize_x,
    });
    let y_solved = solve_axis(AxisInput {
        view_start: viewport.y + margin,
        view_end: (viewport.bottom() - margin).max(viewport.y + margin),
        anchor_start: anchor.y,
        anchor_size: anchor.height,
        popup_size: popup_size.height.max(0.0),
        min_size: spec.min_size.height.max(0.0),
        anchor_side: ay,
        gravity_side: gy,
        offset: spec.offset_y,
        allow_flip: spec.constraint_adjustment.flip_y,
        allow_slide: spec.constraint_adjustment.slide_y,
        allow_resize: spec.constraint_adjustment.resize_y,
    });

    PlacedPopup {
        rect: Rect::new(x_solved.pos, y_solved.pos, x_solved.size, y_solved.size),
        flipped_x: x_solved.flipped,
        flipped_y: y_solved.flipped,
        slid_x: x_solved.slid,
        slid_y: y_solved.slid,
        resized_x: x_solved.resized,
        resized_y: y_solved.resized,
    }
}

struct AxisInput {
    view_start: f32,
    view_end: f32,
    anchor_start: f32,
    anchor_size: f32,
    popup_size: f32,
    min_size: f32,
    anchor_side: AxisSide,
    gravity_side: AxisSide,
    offset: f32,
    allow_flip: bool,
    allow_slide: bool,
    allow_resize: bool,
}

struct AxisOutput {
    pos: f32,
    size: f32,
    flipped: bool,
    slid: bool,
    resized: bool,
}

fn solve_axis(input: AxisInput) -> AxisOutput {
    let mut size = input.popup_size;
    let mut pos = unconstrained_pos(
        input.anchor_start,
        input.anchor_size,
        size,
        input.anchor_side,
        input.gravity_side,
        input.offset,
    );
    let mut flipped = false;
    let mut slid = false;
    let mut resized = false;

    let overflow = |p: f32, s: f32| -> f32 {
        (input.view_start - p).max(0.0) + ((p + s) - input.view_end).max(0.0)
    };

    // 1. Flip
    let initial_overflow = overflow(pos, size);
    if input.allow_flip && initial_overflow > 0.0 {
        let flipped_pos = unconstrained_pos(
            input.anchor_start,
            input.anchor_size,
            size,
            input.anchor_side.flip(),
            input.gravity_side.flip(),
            -input.offset,
        );
        if overflow(flipped_pos, size) < initial_overflow {
            pos = flipped_pos;
            flipped = true;
        }
    }

    // 2. Slide
    if input.allow_slide && overflow(pos, size) > 0.0 {
        let max_pos = (input.view_end - size).max(input.view_start);
        let clamped = pos.clamp(input.view_start, max_pos);
        if (clamped - pos).abs() > f32::EPSILON {
            pos = clamped;
            slid = true;
        }
    }

    // 3. Resize
    if input.allow_resize && overflow(pos, size) > 0.0 {
        let available = (input.view_end - input.view_start).max(0.0);
        let floor = input.min_size.min(available);
        let target_size = available.max(floor).min(size);
        if target_size < size {
            size = target_size;
            resized = true;
            pos = pos.clamp(
                input.view_start,
                (input.view_end - size).max(input.view_start),
            );
        }
    }

    AxisOutput {
        pos,
        size,
        flipped,
        slid,
        resized,
    }
}

fn unconstrained_pos(
    anchor_start: f32,
    anchor_size: f32,
    popup_size: f32,
    anchor_side: AxisSide,
    gravity_side: AxisSide,
    offset: f32,
) -> f32 {
    let anchor_point = match anchor_side {
        AxisSide::Start => anchor_start,
        AxisSide::Center => anchor_start + anchor_size * 0.5,
        AxisSide::End => anchor_start + anchor_size,
    };
    let shifted = anchor_point + offset;
    match gravity_side {
        AxisSide::Start => shifted - popup_size,
        AxisSide::Center => shifted - popup_size * 0.5,
        AxisSide::End => shifted,
    }
}

fn anchor_axes(anchor: PositionerAnchor) -> (AxisSide, AxisSide) {
    match anchor {
        PositionerAnchor::None => (AxisSide::Center, AxisSide::Center),
        PositionerAnchor::Top => (AxisSide::Center, AxisSide::Start),
        PositionerAnchor::Bottom => (AxisSide::Center, AxisSide::End),
        PositionerAnchor::Left => (AxisSide::Start, AxisSide::Center),
        PositionerAnchor::Right => (AxisSide::End, AxisSide::Center),
        PositionerAnchor::TopLeft => (AxisSide::Start, AxisSide::Start),
        PositionerAnchor::BottomLeft => (AxisSide::Start, AxisSide::End),
        PositionerAnchor::TopRight => (AxisSide::End, AxisSide::Start),
        PositionerAnchor::BottomRight => (AxisSide::End, AxisSide::End),
    }
}

fn gravity_axes(gravity: PositionerGravity) -> (AxisSide, AxisSide) {
    match gravity {
        PositionerGravity::None => (AxisSide::Center, AxisSide::Center),
        PositionerGravity::Top => (AxisSide::Center, AxisSide::Start),
        PositionerGravity::Bottom => (AxisSide::Center, AxisSide::End),
        PositionerGravity::Left => (AxisSide::Start, AxisSide::Center),
        PositionerGravity::Right => (AxisSide::End, AxisSide::Center),
        PositionerGravity::TopLeft => (AxisSide::Start, AxisSide::Start),
        PositionerGravity::BottomLeft => (AxisSide::Start, AxisSide::End),
        PositionerGravity::TopRight => (AxisSide::End, AxisSide::Start),
        PositionerGravity::BottomRight => (AxisSide::End, AxisSide::End),
    }
}
