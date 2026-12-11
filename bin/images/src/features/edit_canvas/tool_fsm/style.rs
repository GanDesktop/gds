//! Non-destructive selection style summaries and coalesced style mutation commands.

use std::sync::Arc;

use gds::service::image::ops::{SpotlightShape, StrokeStyle};

use crate::entities::document::{
    AnnotationItem, DocumentState, RgbaColor, ShapeFillMode, TextBackdrop,
};

use super::{
    super::{
        command::EditCommand,
        history::{CoalesceKey, EditHistory, StyleField},
    },
    mode::{
        ActiveInteraction, PropertyValue, SelectionStyleSummary, StyleApplyOutcome, StyleTarget,
        ToolFsm, ToolSettings,
    },
    preview::spotlight_group_range,
};

impl ToolFsm {
    pub fn selection_style_summary(
        &self,
        annotations: &[AnnotationItem],
    ) -> Option<SelectionStyleSummary> {
        let selected = self.selection.selected_items_ordered(annotations);
        if selected.is_empty() {
            return None;
        }
        let color = summarize_property(&selected, AnnotationItem::color, |a, b| a == b);
        let stroke_width = summarize_property(&selected, AnnotationItem::stroke_width, |a, b| {
            (a - b).abs() < 1e-3
        });
        let highlighter_width =
            summarize_property(&selected, AnnotationItem::highlighter_width, |a, b| {
                (a - b).abs() < 1e-3
            });
        let shape_fill_mode =
            summarize_property(&selected, AnnotationItem::shape_fill_mode, |a, b| a == b);
        let stroke_style =
            summarize_property(&selected, AnnotationItem::stroke_style, |a, b| a == b);
        let corner_radius = summarize_property(&selected, AnnotationItem::corner_radius, |a, b| {
            (a - b).abs() < 1e-3
        });
        let marker_diameter =
            summarize_property(&selected, AnnotationItem::marker_diameter, |a, b| {
                (a - b).abs() < 1e-3
            });
        let marker_number =
            summarize_property(&selected, AnnotationItem::marker_number, |a, b| a == b);
        let font_size = summarize_property(&selected, AnnotationItem::font_size, |a, b| {
            (a - b).abs() < 1e-3
        });
        let text_backdrop =
            summarize_property(&selected, AnnotationItem::text_backdrop, |a, b| a == b);
        let mosaic_block_size =
            summarize_property(&selected, AnnotationItem::mosaic_block_size, |a, b| a == b);
        let blur_radius = summarize_property(&selected, AnnotationItem::blur_radius, |a, b| a == b);
        let spotlight_shape =
            summarize_property(&selected, AnnotationItem::spotlight_shape, |a, b| a == b);
        let spotlight_opacity =
            summarize_property(&selected, AnnotationItem::spotlight_opacity, |a, b| a == b);
        let font_family = summarize_property(&selected, AnnotationItem::font_family, |a, b| a == b);
        Some(SelectionStyleSummary {
            marker_diameter,
            marker_number,
            font_family,
            count: selected.len(),
            color,
            stroke_width,
            highlighter_width,
            shape_fill_mode,
            stroke_style,
            corner_radius,
            font_size,
            text_backdrop,
            mosaic_block_size,
            blur_radius,
            spotlight_shape,
            spotlight_opacity,
        })
    }

    pub fn apply_color(
        &mut self,
        color: RgbaColor,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        if let ActiveInteraction::EditingText(draft) = &mut self.interaction {
            draft.color = color;
            return StyleApplyOutcome::UpdatedTextDraft;
        }
        self.apply_style_change(
            StyleField::Color,
            doc,
            history,
            |settings| settings.color = color,
            |item| item.with_color(color),
        )
    }

    pub fn apply_stroke_width(
        &mut self,
        width: f32,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        self.apply_style_change(
            StyleField::StrokeWidth,
            doc,
            history,
            |settings| settings.stroke_width = width,
            |item| item.with_stroke_width(width),
        )
    }

    pub fn apply_marker_diameter(
        &mut self,
        diameter: f32,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        self.apply_style_change(
            StyleField::MarkerDiameter,
            doc,
            history,
            |settings| settings.marker_diameter = diameter,
            |item| item.with_marker_diameter(diameter),
        )
    }

    pub fn apply_font_family(
        &mut self,
        family: String,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        if let ActiveInteraction::EditingText(draft) = &mut self.interaction {
            draft.family = family;
            return StyleApplyOutcome::UpdatedTextDraft;
        }
        self.apply_style_change(
            StyleField::FontFamily,
            doc,
            history,
            |settings| settings.font_family.clone_from(&family),
            |item| item.with_font_family(&family),
        )
    }

    pub fn apply_font_size(
        &mut self,
        size: f32,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        if let ActiveInteraction::EditingText(draft) = &mut self.interaction {
            if let super::mode::TextEditTarget::New { position } = &mut draft.target {
                let old_size = draft.font_size.max(8.0);
                let new_size = size.max(8.0);
                position.y += (old_size - new_size) * super::mode::TEXT_FIRST_LINE_CENTER_RATIO;
            }
            draft.font_size = size;
            return StyleApplyOutcome::UpdatedTextDraft;
        }
        self.apply_style_change(
            StyleField::FontSize,
            doc,
            history,
            |settings| settings.font_size = size,
            |item| item.with_font_size(size),
        )
    }

    pub fn apply_mosaic_block_size(
        &mut self,
        block_size: u32,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        self.apply_style_change(
            StyleField::MosaicBlockSize,
            doc,
            history,
            |settings| settings.mosaic_block_size = block_size,
            |item| item.with_mosaic_block_size(block_size),
        )
    }

    pub fn apply_blur_radius(
        &mut self,
        radius: u32,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        self.apply_style_change(
            StyleField::BlurRadius,
            doc,
            history,
            |settings| settings.blur_radius = radius,
            |item| item.with_blur_radius(radius),
        )
    }

    pub fn apply_highlighter_width(
        &mut self,
        width: f32,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        self.apply_style_change(
            StyleField::HighlighterWidth,
            doc,
            history,
            |settings| settings.highlighter_width = width,
            |item| item.with_highlighter_width(width),
        )
    }

    pub fn apply_shape_fill_mode(
        &mut self,
        mode: ShapeFillMode,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        self.apply_style_change(
            StyleField::ShapeFillMode,
            doc,
            history,
            |settings| settings.shape_fill_mode = mode,
            |item| item.with_shape_fill_mode(mode),
        )
    }

    pub fn apply_stroke_style(
        &mut self,
        style: StrokeStyle,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        self.apply_style_change(
            StyleField::StrokeStyle,
            doc,
            history,
            |settings| settings.stroke_style = style,
            |item| item.with_stroke_style(style),
        )
    }

    pub fn apply_corner_radius(
        &mut self,
        radius: f32,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        self.apply_style_change(
            StyleField::CornerRadius,
            doc,
            history,
            |settings| settings.corner_radius = radius,
            |item| item.with_corner_radius(radius),
        )
    }

    pub fn apply_text_backdrop(
        &mut self,
        backdrop: TextBackdrop,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        if let ActiveInteraction::EditingText(draft) = &mut self.interaction {
            draft.backdrop = backdrop;
            return StyleApplyOutcome::UpdatedTextDraft;
        }
        self.apply_style_change(
            StyleField::TextBackdrop,
            doc,
            history,
            |settings| settings.text_backdrop = backdrop,
            |item| item.with_text_backdrop(backdrop),
        )
    }

    pub fn apply_spotlight_shape(
        &mut self,
        shape: SpotlightShape,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        self.apply_style_change(
            StyleField::SpotlightShape,
            doc,
            history,
            |settings| settings.spotlight_shape = shape,
            |item| item.with_spotlight_shape(shape),
        )
    }

    pub fn apply_spotlight_opacity(
        &mut self,
        opacity: u8,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        match self.style_target() {
            Some(StyleTarget::Tool) => {
                self.settings.spotlight_opacity = opacity;
                return StyleApplyOutcome::None;
            }
            Some(StyleTarget::Objects) => {}
            _ => return StyleApplyOutcome::None,
        }
        let Some(doc) = doc else {
            return StyleApplyOutcome::None;
        };
        // Consecutive spotlights share one dim scrim, so update the entire contiguous group together.
        let mut group_indices = vec![false; doc.annotations.len()];
        for (idx, item) in doc.annotations.iter().enumerate() {
            if self.selection.contains(item.id) && item.spotlight_opacity().is_some() {
                for slot in &mut group_indices[spotlight_group_range(&doc.annotations, idx)] {
                    *slot = true;
                }
            }
        }
        let mut before = Vec::new();
        let mut after = Vec::new();
        for (idx, item) in doc.annotations.iter().enumerate() {
            if group_indices[idx]
                && let Some(updated) = item.with_spotlight_opacity(opacity)
                && updated != *item
            {
                before.push(item.clone());
                after.push(updated);
            }
        }
        if after.is_empty() {
            return StyleApplyOutcome::None;
        }
        history.apply_coalesced(
            CoalesceKey::StyleChange {
                selection_hash: self.selection.selection_hash(),
                field: StyleField::SpotlightOpacity,
            },
            EditCommand::UpdateAnnotations {
                before: Arc::from(before),
                after: Arc::from(after),
            },
            doc,
        );
        StyleApplyOutcome::Committed
    }

    pub fn apply_marker_number(
        &mut self,
        number: u32,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
    ) -> StyleApplyOutcome {
        self.apply_style_change(
            StyleField::MarkerNumber,
            doc,
            history,
            |_| {},
            |item| item.with_marker_number(number),
        )
    }

    fn apply_style_change(
        &mut self,
        field: StyleField,
        doc: Option<&mut DocumentState>,
        history: &mut EditHistory,
        update_tool: impl FnOnce(&mut ToolSettings),
        transform: impl Fn(&AnnotationItem) -> Option<AnnotationItem>,
    ) -> StyleApplyOutcome {
        match self.style_target() {
            Some(StyleTarget::Tool) => {
                update_tool(&mut self.settings);
                return StyleApplyOutcome::None;
            }
            Some(StyleTarget::Objects) => {}
            _ => return StyleApplyOutcome::None,
        }
        let Some(doc) = doc else {
            return StyleApplyOutcome::None;
        };
        let mut before = Vec::new();
        let mut after = Vec::new();
        for item in self.selection.selected_items_ordered(&doc.annotations) {
            if let Some(updated) = transform(&item)
                && updated != item
            {
                before.push(item);
                after.push(updated);
            }
        }
        if after.is_empty() {
            return StyleApplyOutcome::None;
        }
        history.apply_coalesced(
            CoalesceKey::StyleChange {
                selection_hash: self.selection.selection_hash(),
                field,
            },
            EditCommand::UpdateAnnotations {
                before: Arc::from(before),
                after: Arc::from(after),
            },
            doc,
        );
        StyleApplyOutcome::Committed
    }
}

fn summarize_property<T>(
    items: &[AnnotationItem],
    getter: impl Fn(&AnnotationItem) -> Option<T>,
    eq: impl Fn(&T, &T) -> bool,
) -> PropertyValue<T> {
    let mut first: Option<T> = None;
    let mut mixed = false;
    for item in items {
        let Some(val) = getter(item) else {
            continue;
        };
        match &first {
            None => first = Some(val),
            Some(prev) => {
                if !eq(prev, &val) {
                    mixed = true;
                }
            }
        }
    }
    match (first, mixed) {
        (None, _) => PropertyValue::Unsupported,
        (Some(_), true) => PropertyValue::Mixed,
        (Some(val), false) => PropertyValue::Uniform(val),
    }
}
