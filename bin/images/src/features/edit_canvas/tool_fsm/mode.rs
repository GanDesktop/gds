//! Tool modes, settings, active interaction states, and FSM transition outcomes.

use std::sync::Arc;

use gds::service::image::{
    PixelRect,
    ops::{SpotlightShape, StrokeStyle},
};

use crate::{
    entities::document::{AnnotationId, AnnotationItem, RgbaColor, ShapeFillMode, TextBackdrop},
    shared::geometry::{Point2, Rect2, ViewportTransform},
};

use super::super::{hit_test::HandleKind, manipulate::ResizeModifiers, selection::SelectionSet};

pub const DEFAULT_HIGHLIGHTER_OPACITY: f32 = 0.48;
pub const DEFAULT_SPOTLIGHT_OPACITY: u8 = 140;
/// Vertical offset (in `font_size` multiples) from `AnnotationKind::Text::position.y` to the
/// visual center of the first line. SVG renders line 0's baseline at `position.y + font_size`,
/// placing Latin cap-height and CJK glyphs centered around `position.y + 0.625 * font_size`.
pub(super) const TEXT_FIRST_LINE_CENTER_RATIO: f32 = 0.625;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, strum::EnumIter)]
pub enum ToolMode {
    #[default]
    Pointer,
    Pan,
    Eyedropper,
    Crop,
    Rect,
    Ellipse,
    Arrow,
    Line,
    Brush,
    Highlighter,
    Text,
    Number,
    Mosaic,
    Blur,
    Spotlight,
}

impl ToolMode {
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Pointer => "tool-select",
            Self::Pan => "tool-pan",
            Self::Eyedropper => "tool-eyedropper",
            Self::Crop => "tool-crop",
            Self::Rect => "tool-rect",
            Self::Ellipse => "tool-ellipse",
            Self::Arrow => "tool-arrow",
            Self::Line => "tool-line",
            Self::Brush => "tool-brush",
            Self::Highlighter => "tool-highlighter",
            Self::Text => "tool-text",
            Self::Number => "tool-number",
            Self::Mosaic => "tool-mosaic",
            Self::Blur => "tool-blur",
            Self::Spotlight => "tool-spotlight",
        }
    }

    pub const fn element_id(self) -> &'static str {
        self.label_key()
    }

    /// Whether this tool is restricted to editable static images.
    pub const fn requires_editing(self) -> bool {
        !matches!(self, Self::Pan)
    }

    pub const fn is_configurable(self) -> bool {
        matches!(
            self,
            Self::Rect
                | Self::Ellipse
                | Self::Arrow
                | Self::Line
                | Self::Brush
                | Self::Highlighter
                | Self::Text
                | Self::Number
                | Self::Mosaic
                | Self::Blur
                | Self::Spotlight
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CropAspect {
    #[default]
    Free,
    Original,
    Square,
    Ratio16x9,
    Ratio4x3,
    Ratio3x2,
}

impl CropAspect {
    pub const ALL: [Self; 6] = [
        Self::Free,
        Self::Original,
        Self::Square,
        Self::Ratio16x9,
        Self::Ratio4x3,
        Self::Ratio3x2,
    ];

    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Free => "crop-aspect-free",
            Self::Original => "crop-aspect-original",
            Self::Square => "crop-aspect-1-1",
            Self::Ratio16x9 => "crop-aspect-16-9",
            Self::Ratio4x3 => "crop-aspect-4-3",
            Self::Ratio3x2 => "crop-aspect-3-2",
        }
    }

    pub fn ratio(self, out_w: u32, out_h: u32) -> Option<f32> {
        match self {
            Self::Free => None,
            Self::Original => Some(out_w.max(1) as f32 / out_h.max(1) as f32),
            Self::Square => Some(1.0),
            Self::Ratio16x9 => Some(16.0 / 9.0),
            Self::Ratio4x3 => Some(4.0 / 3.0),
            Self::Ratio3x2 => Some(3.0 / 2.0),
        }
    }
}

/// Computes the crop drag rectangle in image coordinates honoring `aspect` or `shift` (1:1),
/// clamped to canvas bounds `(out_w, out_h)` without distorting the locked aspect ratio.
pub fn crop_drag_rect(
    start: Point2,
    current: Point2,
    shift: bool,
    aspect: CropAspect,
    out_w: u32,
    out_h: u32,
) -> Rect2 {
    if !start.x.is_finite()
        || !start.y.is_finite()
        || !current.x.is_finite()
        || !current.y.is_finite()
        || out_w == 0
        || out_h == 0
    {
        return Rect2::new(0.0, 0.0, 0.0, 0.0);
    }
    let ow = out_w as f32;
    let oh = out_h as f32;
    let start = Point2::new(start.x.clamp(0.0, ow), start.y.clamp(0.0, oh));
    let target_ratio = if shift {
        Some(1.0)
    } else {
        aspect.ratio(out_w, out_h)
    };
    let Some(ratio) = target_ratio.filter(|r| r.is_finite() && *r > 0.0) else {
        let end = Point2::new(current.x.clamp(0.0, ow), current.y.clamp(0.0, oh));
        return ViewportTransform::normalize_drag_rect(start, end);
    };
    let dx = current.x - start.x;
    let dy = current.y - start.y;
    let sx = if dx < 0.0 || (dx == 0.0 && start.x >= ow) {
        -1.0
    } else {
        1.0
    };
    let sy = if dy < 0.0 || (dy == 0.0 && start.y >= oh) {
        -1.0
    } else {
        1.0
    };
    let avail_w = if sx < 0.0 { start.x } else { ow - start.x };
    let avail_h = if sy < 0.0 { start.y } else { oh - start.y };
    let abs_w = dx.abs();
    let abs_h = dy.abs();
    let desired_h = if abs_w >= abs_h * ratio {
        abs_w / ratio
    } else {
        abs_h
    };
    let max_h = avail_h.min(avail_w / ratio);
    let h = desired_h.min(max_h);
    let w = h * ratio;
    let end = Point2::new(
        (start.x + sx * w).clamp(0.0, ow),
        (start.y + sy * h).clamp(0.0, oh),
    );
    ViewportTransform::normalize_drag_rect(start, end)
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolSettings {
    pub font_family: String,
    pub color: RgbaColor,
    pub stroke_width: f32,
    pub highlighter_width: f32,
    pub shape_fill_mode: ShapeFillMode,
    pub stroke_style: StrokeStyle,
    pub corner_radius: f32,
    pub marker_diameter: f32,
    pub font_size: f32,
    pub text_backdrop: TextBackdrop,
    pub mosaic_block_size: u32,
    pub blur_radius: u32,
    pub spotlight_shape: SpotlightShape,
    pub spotlight_opacity: u8,
    pub crop_aspect: CropAspect,
}

impl Default for ToolSettings {
    fn default() -> Self {
        Self {
            color: RgbaColor::RED,
            font_family: "sans-serif".into(),
            stroke_width: 3.0,
            highlighter_width: 22.0,
            shape_fill_mode: ShapeFillMode::Outline,
            stroke_style: StrokeStyle::Solid,
            corner_radius: 0.0,
            marker_diameter: 32.0,
            font_size: 24.0,
            text_backdrop: TextBackdrop::Plain,
            mosaic_block_size: 14,
            blur_radius: 8,
            spotlight_shape: SpotlightShape::Rect,
            spotlight_opacity: DEFAULT_SPOTLIGHT_OPACITY,
            crop_aspect: CropAspect::Free,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropertyValue<T> {
    Uniform(T),
    Mixed,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SelectionStyleSummary {
    pub font_family: PropertyValue<String>,
    pub count: usize,
    pub color: PropertyValue<RgbaColor>,
    pub stroke_width: PropertyValue<f32>,
    pub highlighter_width: PropertyValue<f32>,
    pub shape_fill_mode: PropertyValue<ShapeFillMode>,
    pub stroke_style: PropertyValue<StrokeStyle>,
    pub corner_radius: PropertyValue<f32>,
    pub marker_diameter: PropertyValue<f32>,
    pub marker_number: PropertyValue<u32>,
    pub font_size: PropertyValue<f32>,
    pub text_backdrop: PropertyValue<TextBackdrop>,
    pub mosaic_block_size: PropertyValue<u32>,
    pub blur_radius: PropertyValue<u32>,
    pub spotlight_shape: PropertyValue<SpotlightShape>,
    pub spotlight_opacity: PropertyValue<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TextEditTarget {
    New {
        position: Point2,
    },
    Existing {
        id: AnnotationId,
        original: AnnotationItem,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextDraft {
    pub family: String,
    pub target: TextEditTarget,
    pub color: RgbaColor,
    pub font_size: f32,
    pub backdrop: TextBackdrop,
    pub preview_content: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl PointerModifiers {
    pub(super) const fn to_resize(self) -> ResizeModifiers {
        ResizeModifiers {
            shift: self.shift,
            ctrl: self.ctrl,
            alt: self.alt,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ActiveInteraction {
    #[default]
    Idle,
    PendingClickOrMove {
        hit_id: AnnotationId,
        start_vp: Point2,
        start_img: Point2,
        modifiers: PointerModifiers,
        selection_snapshot: SelectionSet,
        originals: Arc<[AnnotationItem]>,
        first_changed_idx: usize,
    },
    Moving {
        start_img: Point2,
        current_img: Point2,
        shift: bool,
        originals: Arc<[AnnotationItem]>,
        first_changed_idx: usize,
    },
    DuplicatingMove {
        start_img: Point2,
        current_img: Point2,
        shift: bool,
        originals: Arc<[AnnotationItem]>,
        clone_ids: Arc<[AnnotationId]>,
        first_changed_idx: usize,
    },
    Resizing {
        target_id: AnnotationId,
        handle: HandleKind,
        original: AnnotationItem,
        current_img: Point2,
        modifiers: PointerModifiers,
        first_changed_idx: usize,
    },
    Marquee {
        start_img: Point2,
        current_img: Point2,
        shift: bool,
        initial_selection: SelectionSet,
    },
    Creating {
        tool: ToolMode,
        start_img: Point2,
        current_img: Point2,
        shift: bool,
    },
    DrawingBrush {
        tool: ToolMode,
        points: Vec<Point2>,
        last_vp: Point2,
        current_img: Point2,
    },
    EditingText(TextDraft),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerDownInput {
    pub vp_pt: Point2,
    pub img_pt: Point2,
    pub scale: f32,
    pub modifiers: PointerModifiers,
    pub click_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointerDownOutcome {
    None,
    SelectionChanged,
    NeedsTransientPreview,
    OpenTextEditor { initial_text: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerMoveOutcome {
    None,
    ChromeOnly,
    NeedsTransientPreview { first_changed_idx: usize },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FinishOutcome {
    None,
    SelectionChanged,
    CropStaged(PixelRect),
    Committed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelOutcome {
    None,
    ClearedOverlay,
    NeedsRestoreComplete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleApplyOutcome {
    None,
    UpdatedTextDraft,
    Committed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StyleTarget {
    Tool,
    Objects,
    TextDraft,
    Crop,
}

#[derive(Default)]
pub struct ToolFsm {
    pub tool: ToolMode,
    pub settings: ToolSettings,
    pub selection: SelectionSet,
    pub staged_crop: Option<PixelRect>,
    pub next_number_override: Option<u32>,
    pub interaction: ActiveInteraction,
}

impl ToolFsm {
    pub const fn is_pointer_gesture(&self) -> bool {
        matches!(
            self.interaction,
            ActiveInteraction::PendingClickOrMove { .. }
                | ActiveInteraction::Moving { .. }
                | ActiveInteraction::DuplicatingMove { .. }
                | ActiveInteraction::Resizing { .. }
                | ActiveInteraction::Marquee { .. }
                | ActiveInteraction::Creating { .. }
                | ActiveInteraction::DrawingBrush { .. }
        )
    }

    pub const fn is_editing_text(&self) -> bool {
        matches!(self.interaction, ActiveInteraction::EditingText(_))
    }

    pub fn style_target(&self) -> Option<StyleTarget> {
        if self.is_editing_text() {
            Some(StyleTarget::TextDraft)
        } else if self.tool == ToolMode::Crop {
            Some(StyleTarget::Crop)
        } else if self.tool.is_configurable() {
            Some(StyleTarget::Tool)
        } else if self.tool == ToolMode::Pointer && !self.selection.is_empty() {
            Some(StyleTarget::Objects)
        } else {
            None
        }
    }
}
