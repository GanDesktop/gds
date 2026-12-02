//! Transient gesture annotation previews and drag-creation geometry helpers.

use std::sync::Arc;

use crate::{
    entities::document::{AnnotationId, AnnotationItem, AnnotationKind, DocumentState},
    shared::geometry::{Point2, ViewportTransform},
};

use super::{
    super::manipulate::{resize_item_with_handle, snap_angle_15, translate_group},
    mode::{
        ActiveInteraction, DEFAULT_HIGHLIGHTER_OPACITY, TextEditTarget, ToolFsm, ToolMode,
        ToolSettings,
    },
};

pub(super) const MIN_DRAW_DRAG_PX: f32 = 2.0;

pub(super) fn spotlight_insert_index(annotations: &[AnnotationItem]) -> usize {
    annotations
        .iter()
        .rposition(|item| matches!(item.kind, AnnotationKind::Spotlight { .. }))
        .map_or(annotations.len(), |idx| idx + 1)
}

pub(super) fn spotlight_group_start(annotations: &[AnnotationItem], mut idx: usize) -> usize {
    idx = idx.min(annotations.len());
    while idx > 0 && matches!(annotations[idx - 1].kind, AnnotationKind::Spotlight { .. }) {
        idx -= 1;
    }
    idx
}

pub(super) fn spotlight_group_range(
    annotations: &[AnnotationItem],
    idx: usize,
) -> std::ops::Range<usize> {
    let start = spotlight_group_start(annotations, idx);
    let mut end = idx.min(annotations.len());
    while end < annotations.len()
        && matches!(annotations[end].kind, AnnotationKind::Spotlight { .. })
    {
        end += 1;
    }
    start..end
}

impl ToolFsm {
    pub fn effective_next_number(&self, doc: &DocumentState) -> u32 {
        self.next_number_override
            .unwrap_or_else(|| next_number(doc))
            .clamp(1, 999)
    }

    /// Returns `(first_changed_idx, snapshot)` whenever the active interaction modifies canvas
    /// artwork that should render through the incremental `GestureSession` pipeline.
    pub fn transient_annotations(
        &self,
        doc: &DocumentState,
    ) -> Option<(usize, Arc<[AnnotationItem]>)> {
        match &self.interaction {
            ActiveInteraction::Moving {
                start_img,
                current_img,
                shift,
                originals,
                first_changed_idx,
            } => {
                let (moved, _, _) = translate_group(
                    originals,
                    current_img.x - start_img.x,
                    current_img.y - start_img.y,
                    *shift,
                );
                let mut next = doc.annotations.clone();
                for replacement in moved {
                    if let Some(slot) = next.iter_mut().find(|item| item.id == replacement.id) {
                        *slot = replacement;
                    }
                }
                let effective_idx = if originals
                    .iter()
                    .any(|item| matches!(item.kind, AnnotationKind::Spotlight { .. }))
                {
                    spotlight_group_start(&doc.annotations, *first_changed_idx)
                } else {
                    *first_changed_idx
                };
                Some((effective_idx, Arc::from(next)))
            }
            ActiveInteraction::DuplicatingMove {
                start_img,
                current_img,
                shift,
                originals,
                clone_ids,
                first_changed_idx,
            } => {
                let (moved, _, _) = translate_group(
                    originals,
                    current_img.x - start_img.x,
                    current_img.y - start_img.y,
                    *shift,
                );
                let mut next = doc.annotations.clone();
                let mut number = self.effective_next_number(doc);
                let all_spotlights = originals
                    .iter()
                    .all(|item| matches!(item.kind, AnnotationKind::Spotlight { .. }));
                let insert_idx = if all_spotlights {
                    spotlight_insert_index(&doc.annotations)
                } else {
                    next.len()
                };
                let mut clones = Vec::with_capacity(moved.len());
                for (mut item, &clone_id) in moved.into_iter().zip(clone_ids.iter()) {
                    renumber_copy(&mut item, &mut number);
                    item.id = clone_id;
                    clones.push(item);
                }
                next.splice(insert_idx..insert_idx, clones);
                let effective_idx = if all_spotlights {
                    spotlight_group_start(&doc.annotations, insert_idx)
                } else {
                    *first_changed_idx
                };
                Some((effective_idx, Arc::from(next)))
            }
            ActiveInteraction::Resizing {
                target_id,
                handle,
                original,
                current_img,
                modifiers,
                first_changed_idx,
            } => {
                let updated =
                    resize_item_with_handle(original, *handle, *current_img, modifiers.to_resize());
                let mut next = doc.annotations.clone();
                if let Some(slot) = next.iter_mut().find(|item| item.id == *target_id) {
                    *slot = updated;
                }
                let effective_idx = if matches!(original.kind, AnnotationKind::Spotlight { .. }) {
                    spotlight_group_start(&doc.annotations, *first_changed_idx)
                } else {
                    *first_changed_idx
                };
                Some((effective_idx, Arc::from(next)))
            }
            ActiveInteraction::Creating {
                tool,
                start_img,
                current_img,
                shift,
            } => {
                if *tool == ToolMode::Crop {
                    return None;
                }
                let mut next = doc.annotations.clone();
                let preview_id = AnnotationId(doc.next_annotation_id.saturating_add(1_000_000));
                let (insert_idx, first_idx) = if *tool == ToolMode::Spotlight {
                    let insert = spotlight_insert_index(&doc.annotations);
                    (insert, spotlight_group_start(&doc.annotations, insert))
                } else {
                    (doc.annotations.len(), doc.annotations.len())
                };
                if let Some(item) = build_annotation_from_drag(
                    *tool,
                    *start_img,
                    *current_img,
                    *shift,
                    &self.settings,
                    preview_id,
                    self.effective_next_number(doc),
                ) {
                    next.insert(insert_idx, item);
                }
                Some((first_idx, Arc::from(next)))
            }
            ActiveInteraction::DrawingBrush {
                tool,
                points,
                current_img,
                ..
            } => {
                let idx = doc.annotations.len();
                let mut next = doc.annotations.clone();
                let finalized = finish_brush_points(points, *current_img);
                if !finalized.is_empty() {
                    let kind = build_freehand_kind(*tool, finalized, &self.settings);
                    next.push(AnnotationItem {
                        id: AnnotationId(doc.next_annotation_id.saturating_add(1_000_000)),
                        kind,
                    });
                }
                Some((idx, Arc::from(next)))
            }
            ActiveInteraction::EditingText(draft) => match &draft.target {
                TextEditTarget::New { position } => {
                    let trimmed = draft.preview_content.trim();
                    let mut next = doc.annotations.clone();
                    if !trimmed.is_empty() {
                        next.push(AnnotationItem {
                            id: AnnotationId(doc.next_annotation_id.saturating_add(1_000_000)),
                            kind: AnnotationKind::Text {
                                position: *position,
                                content: trimmed.to_owned(),
                                color: draft.color,
                                family: draft.family.clone(),
                                font_size: draft.font_size,
                                backdrop: draft.backdrop,
                            },
                        });
                    }
                    Some((doc.annotations.len(), Arc::from(next)))
                }
                TextEditTarget::Existing { id, original } => {
                    let idx = doc.annotations.iter().position(|item| item.id == *id)?;
                    let position = match &original.kind {
                        AnnotationKind::Text { position, .. } => *position,
                        _ => return None,
                    };
                    let mut next = doc.annotations.clone();
                    next[idx] = AnnotationItem {
                        id: *id,
                        kind: AnnotationKind::Text {
                            position,
                            content: draft.preview_content.trim().to_owned(),
                            color: draft.color,
                            family: draft.family.clone(),
                            font_size: draft.font_size,
                            backdrop: draft.backdrop,
                        },
                    };
                    Some((idx, Arc::from(next)))
                }
            },
            ActiveInteraction::Idle
            | ActiveInteraction::PendingClickOrMove { .. }
            | ActiveInteraction::Marquee { .. } => None,
        }
    }
}

pub(super) fn build_freehand_kind(
    tool: ToolMode,
    points: Vec<Point2>,
    settings: &ToolSettings,
) -> AnnotationKind {
    if tool == ToolMode::Highlighter {
        AnnotationKind::Highlighter {
            points,
            color: settings.color,
            stroke_width: settings.highlighter_width,
            opacity: DEFAULT_HIGHLIGHTER_OPACITY,
        }
    } else {
        AnnotationKind::Brush {
            points,
            color: settings.color,
            stroke_width: settings.stroke_width,
        }
    }
}

pub(super) fn build_annotation_from_drag(
    tool: ToolMode,
    start: Point2,
    current: Point2,
    shift: bool,
    settings: &ToolSettings,
    id: AnnotationId,
    next_badge_number: u32,
) -> Option<AnnotationItem> {
    if !current.x.is_finite() || !current.y.is_finite() {
        return None;
    }
    if tool == ToolMode::Number {
        return Some(AnnotationItem {
            id,
            kind: AnnotationKind::Number {
                center: current,
                number: next_badge_number.clamp(1, 999),
                radius: settings.marker_diameter * 0.5,
                color: settings.color,
            },
        });
    }
    if !start.x.is_finite() || !start.y.is_finite() {
        return None;
    }
    let end = if shift && matches!(tool, ToolMode::Arrow | ToolMode::Line) {
        snap_angle_15(start, current)
    } else if shift
        && matches!(
            tool,
            ToolMode::Rect | ToolMode::Ellipse | ToolMode::Spotlight
        )
    {
        let dx = current.x - start.x;
        let dy = current.y - start.y;
        let side = dx.abs().max(dy.abs());
        Point2::new(
            start.x + side * if dx >= 0.0 { 1.0 } else { -1.0 },
            start.y + side * if dy >= 0.0 { 1.0 } else { -1.0 },
        )
    } else {
        current
    };
    if !end.x.is_finite() || !end.y.is_finite() {
        return None;
    }

    let dx = (end.x - start.x).abs();
    let dy = (end.y - start.y).abs();
    if !dx.is_finite() || !dy.is_finite() || (dx < MIN_DRAW_DRAG_PX && dy < MIN_DRAW_DRAG_PX) {
        return None;
    }

    let kind = match tool {
        ToolMode::Rect => {
            let norm = ViewportTransform::normalize_drag_rect(start, end);
            if !norm.width.is_finite()
                || !norm.height.is_finite()
                || norm.width < 1.0
                || norm.height < 1.0
            {
                return None;
            }
            AnnotationKind::Rect {
                rect: norm,
                stroke: settings.color,
                stroke_width: settings.stroke_width,
                fill_mode: settings.shape_fill_mode,
                stroke_style: settings.stroke_style,
                corner_radius: settings.corner_radius,
            }
        }
        ToolMode::Ellipse => {
            let norm = ViewportTransform::normalize_drag_rect(start, end);
            if !norm.width.is_finite()
                || !norm.height.is_finite()
                || norm.width < 1.0
                || norm.height < 1.0
            {
                return None;
            }
            AnnotationKind::Ellipse {
                rect: norm,
                stroke: settings.color,
                stroke_width: settings.stroke_width,
                fill_mode: settings.shape_fill_mode,
                stroke_style: settings.stroke_style,
            }
        }
        ToolMode::Arrow => AnnotationKind::Arrow {
            start,
            end,
            color: settings.color,
            stroke_width: settings.stroke_width,
            stroke_style: settings.stroke_style,
        },
        ToolMode::Line => AnnotationKind::Line {
            start,
            end,
            color: settings.color,
            stroke_width: settings.stroke_width,
            stroke_style: settings.stroke_style,
        },
        ToolMode::Mosaic => {
            let norm = ViewportTransform::normalize_drag_rect(start, end);
            if !norm.width.is_finite()
                || !norm.height.is_finite()
                || norm.width < 1.0
                || norm.height < 1.0
            {
                return None;
            }
            AnnotationKind::Mosaic {
                region: norm,
                block_size: settings.mosaic_block_size,
            }
        }
        ToolMode::Blur => {
            let norm = ViewportTransform::normalize_drag_rect(start, end);
            if !norm.width.is_finite()
                || !norm.height.is_finite()
                || norm.width < 1.0
                || norm.height < 1.0
            {
                return None;
            }
            AnnotationKind::GaussianBlur {
                region: norm,
                radius: settings.blur_radius,
            }
        }
        ToolMode::Spotlight => {
            let norm = ViewportTransform::normalize_drag_rect(start, end);
            if !norm.width.is_finite()
                || !norm.height.is_finite()
                || norm.width < 1.0
                || norm.height < 1.0
            {
                return None;
            }
            AnnotationKind::Spotlight {
                region: norm,
                shape: settings.spotlight_shape,
                corner_radius: settings.corner_radius,
                dim_opacity: settings.spotlight_opacity,
            }
        }
        ToolMode::Pointer
        | ToolMode::Pan
        | ToolMode::Eyedropper
        | ToolMode::Crop
        | ToolMode::Brush
        | ToolMode::Highlighter
        | ToolMode::Number
        | ToolMode::Text => {
            return None;
        }
    };

    Some(AnnotationItem { id, kind })
}

pub(super) fn finish_brush_points(points: &[Point2], current_img: Point2) -> Vec<Point2> {
    let mut out = points.to_vec();
    if current_img.x.is_finite() && current_img.y.is_finite() {
        let should_push = out.last().is_none_or(|last| {
            let dist = (current_img.x - last.x).hypot(current_img.y - last.y);
            dist.is_finite() && dist >= 0.25
        });
        if should_push {
            out.push(current_img);
        }
    }
    out
}

pub(super) fn next_number(doc: &DocumentState) -> u32 {
    doc.annotations
        .iter()
        .filter_map(|item| match item.kind {
            AnnotationKind::Number { number, .. } => Some(number),
            _ => None,
        })
        .max()
        .unwrap_or(0)
        .saturating_add(1)
        .min(999)
}

pub(super) fn renumber_copy(item: &mut AnnotationItem, next: &mut u32) {
    if let AnnotationKind::Number { number, .. } = &mut item.kind {
        *number = (*next).clamp(1, 999);
        *next = next.saturating_add(1).min(999);
    }
}
