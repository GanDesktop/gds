//! Tool modes, settings, active interaction states, and FSM transition outcomes.

use std::sync::Arc;

use gds::service::image::PixelRect;

use crate::{
    entities::document::{AnnotationId, AnnotationItem, RgbaColor},
    shared::geometry::Point2,
};

use super::super::{hit_test::HandleKind, manipulate::ResizeModifiers, selection::SelectionSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, strum::EnumIter)]
pub enum ToolMode {
    #[default]
    Pointer,
    Pan,
    Crop,
    Rect,
    Ellipse,
    Arrow,
    Line,
    Brush,
    Text,
    Number,
    Mosaic,
    Blur,
}

impl ToolMode {
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Pointer => "tool-select",
            Self::Pan => "tool-pan",
            Self::Crop => "tool-crop",
            Self::Rect => "tool-rect",
            Self::Ellipse => "tool-ellipse",
            Self::Arrow => "tool-arrow",
            Self::Line => "tool-line",
            Self::Brush => "tool-brush",
            Self::Text => "tool-text",
            Self::Number => "tool-number",
            Self::Mosaic => "tool-mosaic",
            Self::Blur => "tool-blur",
        }
    }

    pub const fn element_id(self) -> &'static str {
        self.label_key()
    }

    pub const fn is_configurable(self) -> bool {
        matches!(
            self,
            Self::Rect
                | Self::Ellipse
                | Self::Arrow
                | Self::Line
                | Self::Brush
                | Self::Text
                | Self::Number
                | Self::Mosaic
                | Self::Blur
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolSettings {
    pub font_family: String,
    pub color: RgbaColor,
    pub stroke_width: f32,
    pub marker_diameter: f32,
    pub font_size: f32,
    pub mosaic_block_size: u32,
    pub blur_radius: u32,
}

impl Default for ToolSettings {
    fn default() -> Self {
        Self {
            color: RgbaColor::RED,
            font_family: "sans-serif".into(),
            stroke_width: 3.0,
            marker_diameter: 32.0,
            font_size: 24.0,
            mosaic_block_size: 14,
            blur_radius: 8,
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
    pub marker_diameter: PropertyValue<f32>,
    pub font_size: PropertyValue<f32>,
    pub mosaic_block_size: PropertyValue<u32>,
    pub blur_radius: PropertyValue<u32>,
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
}

#[derive(Default)]
pub struct ToolFsm {
    pub tool: ToolMode,
    pub settings: ToolSettings,
    pub selection: SelectionSet,
    pub staged_crop: Option<PixelRect>,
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
        } else if self.tool.is_configurable() {
            Some(StyleTarget::Tool)
        } else if self.tool == ToolMode::Pointer && !self.selection.is_empty() {
            Some(StyleTarget::Objects)
        } else {
            None
        }
    }
}
