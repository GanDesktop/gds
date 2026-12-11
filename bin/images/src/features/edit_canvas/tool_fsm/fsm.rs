//! Pointer gesture transitions, text draft transactions, and document editing commands.

use std::sync::Arc;

use gds::service::image::{PixelRect, ops::validate_resize_dimensions};

use crate::{
    entities::document::{
        AnnotationId, AnnotationItem, AnnotationKind, DocumentState, SpatialTransformOp,
    },
    shared::geometry::{Point2, ViewportTransform},
};

use super::{
    super::{
        command::EditCommand,
        history::{CoalesceKey, EditHistory},
        hit_test::{HitTarget, hit_test_canvas, hit_test_cycle_stack, marquee_hits},
        manipulate::{
            ReorderOp, compute_duplicate_offset, reorder_annotations, resize_item_with_handle,
            translate_group,
        },
        selection::SelectionSet,
    },
    mode::{
        ActiveInteraction, CancelOutcome, CropAspect, FinishOutcome, PointerDownInput,
        PointerDownOutcome, PointerModifiers, PointerMoveOutcome, TextDraft, TextEditTarget,
        ToolFsm, ToolMode, crop_drag_rect,
    },
    preview::{
        MIN_DRAW_DRAG_PX, build_annotation_from_drag, build_freehand_kind, finish_brush_points,
        renumber_copy, spotlight_group_start, spotlight_insert_index,
    },
};

const DRAG_THRESHOLD_SCREEN_PX: f32 = 3.0;
const MIN_BRUSH_STEP_SCREEN_PX: f32 = 1.5;

impl ToolFsm {
    pub fn set_tool(&mut self, tool: ToolMode, history: &mut EditHistory) -> CancelOutcome {
        let cancel_outcome = self.cancel_pointer_gesture(history);
        if matches!(tool, ToolMode::Pan | ToolMode::Eyedropper | ToolMode::Crop)
            || (tool.is_configurable() && tool != self.tool)
        {
            self.selection.clear();
        }
        if tool != ToolMode::Crop {
            self.staged_crop = None;
        }
        self.tool = tool;
        history.break_coalesce();
        cancel_outcome
    }

    pub fn on_pointer_down(
        &mut self,
        doc: &DocumentState,
        history: &mut EditHistory,
        input: PointerDownInput,
    ) -> PointerDownOutcome {
        if matches!(self.tool, ToolMode::Pan | ToolMode::Eyedropper) {
            return PointerDownOutcome::None;
        }

        if self.tool == ToolMode::Crop {
            history.break_coalesce();
            self.staged_crop = None;
            self.interaction = ActiveInteraction::Creating {
                tool: ToolMode::Crop,
                start_img: input.img_pt,
                current_img: input.img_pt,
                shift: input.modifiers.shift,
            };
            return PointerDownOutcome::None;
        }

        let suppress_handles = self.staged_crop.is_some();
        let effective_selection = if suppress_handles {
            SelectionSet::empty()
        } else {
            self.selection.clone()
        };

        if doc.canvas_bounds().contains(input.img_pt)
            && let Some(hit) = hit_test_canvas(
                &doc.annotations,
                &effective_selection,
                input.img_pt,
                self.tool,
                input.scale,
            )
        {
            match hit {
                HitTarget::Handle { id, handle } => {
                    let Some(idx) = doc.annotations.iter().position(|item| item.id == id) else {
                        return PointerDownOutcome::None;
                    };
                    let original = doc.annotations[idx].clone();
                    let first_changed_idx =
                        if matches!(original.kind, AnnotationKind::Spotlight { .. }) {
                            spotlight_group_start(&doc.annotations, idx)
                        } else {
                            idx
                        };
                    history.break_coalesce();
                    self.interaction = ActiveInteraction::Resizing {
                        target_id: id,
                        handle,
                        original,
                        current_img: input.img_pt,
                        modifiers: input.modifiers,
                        first_changed_idx,
                    };
                    return PointerDownOutcome::NeedsTransientPreview;
                }
                HitTarget::Body { id } => {
                    let Some(hit_idx) = doc.annotations.iter().position(|item| item.id == id)
                    else {
                        return PointerDownOutcome::None;
                    };
                    if input.click_count >= 2
                        && !input.modifiers.alt
                        && !input.modifiers.shift
                        && let Some(initial_text) = self.begin_edit_existing_text(id, doc, history)
                    {
                        return PointerDownOutcome::OpenTextEditor { initial_text };
                    }

                    let (selection_snapshot, selection_changed) =
                        if input.modifiers.shift || self.selection.contains(id) {
                            (self.selection.clone(), false)
                        } else if !input.modifiers.alt {
                            let changed = self.selection.set_single(id);
                            (self.selection.clone(), changed)
                        } else {
                            (SelectionSet::single(id), false)
                        };

                    let drag_ids = if selection_snapshot.contains(id) {
                        selection_snapshot.clone()
                    } else {
                        let mut next = selection_snapshot.clone();
                        next.add(id);
                        next
                    };
                    let originals: Arc<[AnnotationItem]> =
                        Arc::from(drag_ids.selected_items_ordered(&doc.annotations));
                    let first_changed_idx = drag_ids
                        .indices_ascending(&doc.annotations)
                        .into_iter()
                        .next()
                        .unwrap_or(hit_idx);

                    history.break_coalesce();
                    self.interaction = ActiveInteraction::PendingClickOrMove {
                        hit_id: id,
                        start_vp: input.vp_pt,
                        start_img: input.img_pt,
                        modifiers: input.modifiers,
                        selection_snapshot,
                        originals,
                        first_changed_idx,
                    };
                    return if selection_changed {
                        PointerDownOutcome::SelectionChanged
                    } else {
                        PointerDownOutcome::None
                    };
                }
            }
        }

        // Blank canvas hit:
        history.break_coalesce();
        match self.tool {
            ToolMode::Pointer => {
                let initial_selection = if input.modifiers.shift {
                    self.selection.clone()
                } else {
                    self.selection.clear();
                    SelectionSet::empty()
                };
                self.interaction = ActiveInteraction::Marquee {
                    start_img: input.img_pt,
                    current_img: input.img_pt,
                    shift: input.modifiers.shift,
                    initial_selection,
                };
                PointerDownOutcome::SelectionChanged
            }
            ToolMode::Text => {
                let size = self.settings.font_size.max(8.0);
                let pos = Point2::new(
                    input.img_pt.x,
                    input.img_pt.y - size * super::mode::TEXT_FIRST_LINE_CENTER_RATIO,
                );
                self.interaction = ActiveInteraction::EditingText(TextDraft {
                    target: TextEditTarget::New { position: pos },
                    family: self.settings.font_family.clone(),
                    color: self.settings.color,
                    font_size: self.settings.font_size,
                    backdrop: self.settings.text_backdrop,
                    preview_content: String::new(),
                });
                PointerDownOutcome::OpenTextEditor {
                    initial_text: String::new(),
                }
            }
            tool @ (ToolMode::Brush | ToolMode::Highlighter) => {
                let mut points = Vec::with_capacity(32);
                if input.img_pt.x.is_finite() && input.img_pt.y.is_finite() {
                    points.push(input.img_pt);
                }
                self.interaction = ActiveInteraction::DrawingBrush {
                    tool,
                    points,
                    last_vp: input.vp_pt,
                    current_img: input.img_pt,
                };
                PointerDownOutcome::NeedsTransientPreview
            }
            tool => {
                self.interaction = ActiveInteraction::Creating {
                    tool,
                    start_img: input.img_pt,
                    current_img: input.img_pt,
                    shift: input.modifiers.shift,
                };
                PointerDownOutcome::None
            }
        }
    }

    pub fn on_pointer_move(
        &mut self,
        doc: &DocumentState,
        vp_pt: Point2,
        img_pt: Point2,
        modifiers: PointerModifiers,
    ) -> PointerMoveOutcome {
        match &mut self.interaction {
            ActiveInteraction::PendingClickOrMove {
                start_vp,
                start_img,
                modifiers: down_mods,
                originals,
                first_changed_idx,
                ..
            } => {
                let dist = (vp_pt.x - start_vp.x).hypot(vp_pt.y - start_vp.y);
                if !dist.is_finite()
                    || dist < DRAG_THRESHOLD_SCREEN_PX
                    || !img_pt.x.is_finite()
                    || !img_pt.y.is_finite()
                {
                    return PointerMoveOutcome::None;
                }
                let start = *start_img;
                let shift = modifiers.shift;
                let originals_arc = Arc::clone(originals);
                if down_mods.alt || modifiers.alt {
                    let clone_base_id = doc.next_annotation_id.saturating_add(1_000_000);
                    let clone_ids: Arc<[AnnotationId]> = Arc::from(
                        (0..originals_arc.len())
                            .map(|idx| AnnotationId(clone_base_id.saturating_add(idx as u64)))
                            .collect::<Vec<_>>(),
                    );
                    let idx = if originals_arc
                        .iter()
                        .all(|item| matches!(item.kind, AnnotationKind::Spotlight { .. }))
                    {
                        let insert = spotlight_insert_index(&doc.annotations);
                        spotlight_group_start(&doc.annotations, insert)
                    } else {
                        doc.annotations.len()
                    };
                    self.interaction = ActiveInteraction::DuplicatingMove {
                        start_img: start,
                        current_img: img_pt,
                        shift,
                        originals: originals_arc,
                        clone_ids,
                        first_changed_idx: idx,
                    };
                    PointerMoveOutcome::NeedsTransientPreview {
                        first_changed_idx: idx,
                    }
                } else {
                    let idx = if originals_arc
                        .iter()
                        .any(|item| matches!(item.kind, AnnotationKind::Spotlight { .. }))
                    {
                        spotlight_group_start(&doc.annotations, *first_changed_idx)
                    } else {
                        *first_changed_idx
                    };
                    self.interaction = ActiveInteraction::Moving {
                        start_img: start,
                        current_img: img_pt,
                        shift,
                        originals: originals_arc,
                        first_changed_idx: idx,
                    };
                    PointerMoveOutcome::NeedsTransientPreview {
                        first_changed_idx: idx,
                    }
                }
            }
            ActiveInteraction::Moving {
                current_img,
                shift,
                first_changed_idx,
                ..
            }
            | ActiveInteraction::DuplicatingMove {
                current_img,
                shift,
                first_changed_idx,
                ..
            } => {
                *current_img = img_pt;
                *shift = modifiers.shift;
                PointerMoveOutcome::NeedsTransientPreview {
                    first_changed_idx: *first_changed_idx,
                }
            }
            ActiveInteraction::Resizing {
                current_img,
                modifiers: active_mods,
                first_changed_idx,
                ..
            } => {
                *current_img = img_pt;
                *active_mods = modifiers;
                PointerMoveOutcome::NeedsTransientPreview {
                    first_changed_idx: *first_changed_idx,
                }
            }
            ActiveInteraction::Marquee { current_img, .. } => {
                *current_img = img_pt;
                PointerMoveOutcome::ChromeOnly
            }
            ActiveInteraction::Creating {
                tool,
                current_img,
                shift,
                ..
            } => {
                *current_img = img_pt;
                *shift = modifiers.shift;
                if *tool == ToolMode::Crop {
                    PointerMoveOutcome::ChromeOnly
                } else {
                    let first_changed_idx = if *tool == ToolMode::Spotlight {
                        let insert = spotlight_insert_index(&doc.annotations);
                        spotlight_group_start(&doc.annotations, insert)
                    } else {
                        doc.annotations.len()
                    };
                    PointerMoveOutcome::NeedsTransientPreview { first_changed_idx }
                }
            }
            ActiveInteraction::DrawingBrush {
                points,
                last_vp,
                current_img,
                ..
            } => {
                *current_img = img_pt;
                if img_pt.x.is_finite()
                    && img_pt.y.is_finite()
                    && vp_pt.x.is_finite()
                    && vp_pt.y.is_finite()
                    && (points.is_empty()
                        || (vp_pt.x - last_vp.x).hypot(vp_pt.y - last_vp.y)
                            >= MIN_BRUSH_STEP_SCREEN_PX)
                {
                    points.push(img_pt);
                    *last_vp = vp_pt;
                }
                PointerMoveOutcome::NeedsTransientPreview {
                    first_changed_idx: doc.annotations.len(),
                }
            }
            ActiveInteraction::Idle | ActiveInteraction::EditingText(_) => PointerMoveOutcome::None,
        }
    }

    pub fn on_pointer_up(
        &mut self,
        doc: &mut DocumentState,
        history: &mut EditHistory,
        scale: f32,
    ) -> FinishOutcome {
        let current = std::mem::take(&mut self.interaction);
        match current {
            ActiveInteraction::Idle => FinishOutcome::None,
            ActiveInteraction::EditingText(draft) => {
                self.interaction = ActiveInteraction::EditingText(draft);
                FinishOutcome::None
            }
            ActiveInteraction::PendingClickOrMove {
                hit_id,
                start_img,
                modifiers,
                ..
            } => {
                history.break_coalesce();
                if modifiers.alt {
                    let stack = hit_test_cycle_stack(&doc.annotations, start_img, scale);
                    if !stack.is_empty() {
                        let next_id = self
                            .selection
                            .primary()
                            .and_then(|cur| stack.iter().position(|&id| id == cur))
                            .map_or(stack[0], |pos| stack[(pos + 1) % stack.len()]);
                        self.selection.set_single(next_id);
                    }
                } else if modifiers.shift {
                    self.selection.toggle(hit_id);
                } else {
                    self.selection.set_single(hit_id);
                }
                FinishOutcome::SelectionChanged
            }
            ActiveInteraction::Moving {
                start_img,
                current_img,
                shift,
                originals,
                ..
            } => {
                let (moved, dx, dy) = translate_group(
                    &originals,
                    current_img.x - start_img.x,
                    current_img.y - start_img.y,
                    shift,
                );
                if !dx.is_finite() || !dy.is_finite() || (dx.abs() < 1.0 && dy.abs() < 1.0) {
                    return FinishOutcome::None;
                }
                history.apply(
                    EditCommand::UpdateAnnotations {
                        before: originals,
                        after: Arc::from(moved),
                    },
                    doc,
                );
                FinishOutcome::Committed
            }
            ActiveInteraction::DuplicatingMove {
                start_img,
                current_img,
                shift,
                originals,
                ..
            } => {
                let (moved, dx, dy) = translate_group(
                    &originals,
                    current_img.x - start_img.x,
                    current_img.y - start_img.y,
                    shift,
                );
                if !dx.is_finite() || !dy.is_finite() || (dx.abs() < 1.0 && dy.abs() < 1.0) {
                    return FinishOutcome::None;
                }
                self.commit_duplicates(moved, doc, history)
            }
            ActiveInteraction::Resizing {
                original,
                handle,
                current_img,
                modifiers,
                ..
            } => {
                let updated =
                    resize_item_with_handle(&original, handle, current_img, modifiers.to_resize());
                if updated == original {
                    return FinishOutcome::None;
                }
                history.apply(
                    EditCommand::UpdateAnnotations {
                        before: Arc::from([original]),
                        after: Arc::from([updated]),
                    },
                    doc,
                );
                FinishOutcome::Committed
            }
            ActiveInteraction::Marquee {
                start_img,
                current_img,
                shift,
                initial_selection,
            } => {
                history.break_coalesce();
                let rect = ViewportTransform::normalize_drag_rect(start_img, current_img);
                let hits = rect
                    .intersect(doc.canvas_bounds())
                    .map(|area| marquee_hits(&doc.annotations, area))
                    .unwrap_or_default();
                if shift {
                    self.selection = initial_selection;
                    for id in hits {
                        self.selection.add(id);
                    }
                } else {
                    self.selection = SelectionSet::from_ids(hits);
                }
                FinishOutcome::SelectionChanged
            }
            ActiveInteraction::Creating {
                tool,
                start_img,
                current_img,
                shift,
            } => {
                let (out_w, out_h) = doc.output_dimensions();
                if tool == ToolMode::Crop {
                    if !start_img.x.is_finite()
                        || !start_img.y.is_finite()
                        || !current_img.x.is_finite()
                        || !current_img.y.is_finite()
                    {
                        return FinishOutcome::None;
                    }
                    let dx = (current_img.x - start_img.x).abs();
                    let dy = (current_img.y - start_img.y).abs();
                    if !dx.is_finite()
                        || !dy.is_finite()
                        || (dx < MIN_DRAW_DRAG_PX && dy < MIN_DRAW_DRAG_PX)
                    {
                        return FinishOutcome::None;
                    }
                    let norm = crop_drag_rect(
                        start_img,
                        current_img,
                        shift,
                        self.settings.crop_aspect,
                        out_w,
                        out_h,
                    );
                    let Some(rect) = norm.to_clamped_pixel_rect(out_w, out_h) else {
                        return FinishOutcome::None;
                    };
                    if rect.width < 2 || rect.height < 2 {
                        return FinishOutcome::None;
                    }
                    self.staged_crop = Some(rect);
                    return FinishOutcome::CropStaged(rect);
                }

                let preview_id = AnnotationId(doc.next_annotation_id);
                let next_badge_number = self.effective_next_number(doc);
                let Some(mut item) = build_annotation_from_drag(
                    tool,
                    start_img,
                    current_img,
                    shift,
                    &self.settings,
                    preview_id,
                    next_badge_number,
                ) else {
                    return FinishOutcome::None;
                };
                if item.dirty_bounds().intersect(doc.canvas_bounds()).is_none() {
                    return FinishOutcome::None;
                }
                let id = doc.allocate_annotation_id();
                item.id = id;
                if tool == ToolMode::Number
                    && let Some(cur) = self.next_number_override
                {
                    self.next_number_override = Some(cur.saturating_add(1).min(999));
                }
                if tool == ToolMode::Spotlight {
                    let index = spotlight_insert_index(&doc.annotations);
                    history.apply(
                        EditCommand::InsertAnnotations {
                            index,
                            items: Arc::from([item]),
                        },
                        doc,
                    );
                } else {
                    history.apply(EditCommand::AddAnnotations(Arc::from([item])), doc);
                }
                // Auto-select newly created item while preserving the active drawing tool.
                self.selection.set_single(id);
                FinishOutcome::Committed
            }
            ActiveInteraction::DrawingBrush {
                tool,
                points,
                current_img,
                ..
            } => {
                let finalized = finish_brush_points(&points, current_img);
                if finalized.is_empty() {
                    return FinishOutcome::None;
                }
                let preview_id = AnnotationId(doc.next_annotation_id);
                let mut item = AnnotationItem {
                    id: preview_id,
                    kind: build_freehand_kind(tool, finalized, &self.settings),
                };
                if item.dirty_bounds().intersect(doc.canvas_bounds()).is_none() {
                    return FinishOutcome::None;
                }
                let id = doc.allocate_annotation_id();
                item.id = id;
                history.apply(EditCommand::AddAnnotations(Arc::from([item])), doc);
                self.selection.set_single(id);
                FinishOutcome::Committed
            }
        }
    }

    pub fn begin_edit_existing_text(
        &mut self,
        id: AnnotationId,
        doc: &DocumentState,
        history: &mut EditHistory,
    ) -> Option<String> {
        let item = doc.annotations.iter().find(|entry| entry.id == id)?.clone();
        let AnnotationKind::Text {
            content,
            color,
            font_size,
            family,
            backdrop,
            ..
        } = &item.kind
        else {
            return None;
        };
        let initial = content.clone();
        history.break_coalesce();
        self.selection.set_single(id);
        self.interaction = ActiveInteraction::EditingText(TextDraft {
            target: TextEditTarget::Existing {
                id,
                original: item.clone(),
            },
            color: *color,
            family: family.clone(),
            font_size: *font_size,
            backdrop: *backdrop,
            preview_content: initial.clone(),
        });
        Some(initial)
    }

    pub fn update_text_draft_content(&mut self, value: String) -> bool {
        if let ActiveInteraction::EditingText(draft) = &mut self.interaction
            && draft.preview_content != value
        {
            draft.preview_content = value;
            return true;
        }
        false
    }

    pub fn commit_text_draft(
        &mut self,
        text: &str,
        doc: &mut DocumentState,
        history: &mut EditHistory,
    ) -> FinishOutcome {
        let ActiveInteraction::EditingText(draft) = std::mem::take(&mut self.interaction) else {
            return FinishOutcome::None;
        };
        let trimmed = text.trim();
        history.break_coalesce();

        match draft.target {
            TextEditTarget::New { position } => {
                if trimmed.is_empty() || !position.x.is_finite() || !position.y.is_finite() {
                    return FinishOutcome::None;
                }
                let id = AnnotationId(doc.next_annotation_id);
                let item = AnnotationItem {
                    id,
                    kind: AnnotationKind::Text {
                        position,
                        content: trimmed.to_owned(),
                        color: draft.color,
                        family: draft.family.clone(),
                        font_size: draft.font_size,
                        backdrop: draft.backdrop,
                    },
                };
                if item.dirty_bounds().intersect(doc.canvas_bounds()).is_none() {
                    return FinishOutcome::None;
                }
                doc.allocate_annotation_id();
                history.apply(EditCommand::AddAnnotations(Arc::from([item])), doc);
                self.selection.set_single(id);
                FinishOutcome::Committed
            }
            TextEditTarget::Existing { id, original } => {
                if trimmed.is_empty() {
                    let Some(idx) = doc.annotations.iter().position(|entry| entry.id == id) else {
                        return FinishOutcome::None;
                    };
                    history.apply(
                        EditCommand::RemoveAnnotations {
                            removed: Arc::from([(idx, original)]),
                        },
                        doc,
                    );
                    self.selection.reconcile(&doc.annotations);
                    return FinishOutcome::Committed;
                }
                let position = match &original.kind {
                    AnnotationKind::Text { position, .. } => *position,
                    _ => return FinishOutcome::None,
                };
                let updated = AnnotationItem {
                    id,
                    kind: AnnotationKind::Text {
                        position,
                        content: trimmed.to_owned(),
                        color: draft.color,
                        family: draft.family.clone(),
                        font_size: draft.font_size,
                        backdrop: draft.backdrop,
                    },
                };
                if updated == original {
                    return FinishOutcome::None;
                }
                history.apply(
                    EditCommand::UpdateAnnotations {
                        before: Arc::from([original]),
                        after: Arc::from([updated]),
                    },
                    doc,
                );
                self.selection.set_single(id);
                FinishOutcome::Committed
            }
        }
    }

    pub fn cancel_pointer_gesture(&mut self, history: &mut EditHistory) -> CancelOutcome {
        if !self.is_pointer_gesture() {
            return CancelOutcome::None;
        }
        let prev = std::mem::take(&mut self.interaction);
        history.break_coalesce();
        match prev {
            ActiveInteraction::Marquee { .. }
            | ActiveInteraction::Creating {
                tool: ToolMode::Crop,
                ..
            } => CancelOutcome::ClearedOverlay,
            ActiveInteraction::PendingClickOrMove { .. } => CancelOutcome::None,
            _ => CancelOutcome::NeedsRestoreComplete,
        }
    }

    pub fn cancel_active(&mut self, history: &mut EditHistory) -> CancelOutcome {
        history.break_coalesce();
        if !matches!(self.interaction, ActiveInteraction::Idle) {
            let prev = std::mem::take(&mut self.interaction);
            return match prev {
                ActiveInteraction::Marquee { .. }
                | ActiveInteraction::Creating {
                    tool: ToolMode::Crop,
                    ..
                } => CancelOutcome::ClearedOverlay,
                ActiveInteraction::PendingClickOrMove { .. } => CancelOutcome::None,
                ActiveInteraction::EditingText(draft) => match draft.target {
                    TextEditTarget::New { .. } if draft.preview_content.trim().is_empty() => {
                        CancelOutcome::ClearedOverlay
                    }
                    _ => CancelOutcome::NeedsRestoreComplete,
                },
                _ => CancelOutcome::NeedsRestoreComplete,
            };
        }
        if self.staged_crop.take().is_some() {
            return CancelOutcome::ClearedOverlay;
        }
        CancelOutcome::None
    }

    pub fn delete_selected_or_crop(
        &mut self,
        doc: &mut DocumentState,
        history: &mut EditHistory,
    ) -> FinishOutcome {
        if !self.selection.is_empty() {
            let removed: Vec<(usize, AnnotationItem)> = doc
                .annotations
                .iter()
                .enumerate()
                .filter(|(_, item)| self.selection.contains(item.id))
                .map(|(idx, item)| (idx, item.clone()))
                .collect();
            self.selection.clear();
            history.break_coalesce();
            if removed.is_empty() {
                return FinishOutcome::SelectionChanged;
            }
            history.apply(
                EditCommand::RemoveAnnotations {
                    removed: Arc::from(removed),
                },
                doc,
            );
            return FinishOutcome::Committed;
        }
        if self.staged_crop.take().is_some() {
            history.break_coalesce();
            return FinishOutcome::SelectionChanged;
        }
        FinishOutcome::None
    }

    pub fn duplicate_selected(
        &mut self,
        doc: &mut DocumentState,
        history: &mut EditHistory,
    ) -> FinishOutcome {
        if self.selection.is_empty() {
            return FinishOutcome::None;
        }
        let originals = self.selection.selected_items_ordered(&doc.annotations);
        if originals.is_empty() {
            return FinishOutcome::None;
        }
        let (out_w, out_h) = doc.output_dimensions();
        let (dx, dy) = compute_duplicate_offset(&originals, out_w, out_h);
        let moved: Vec<AnnotationItem> = originals
            .iter()
            .map(|item| item.translated(dx, dy))
            .collect();
        self.commit_duplicates(moved, doc, history)
    }

    fn commit_duplicates(
        &mut self,
        items: Vec<AnnotationItem>,
        doc: &mut DocumentState,
        history: &mut EditHistory,
    ) -> FinishOutcome {
        if items.is_empty() {
            return FinishOutcome::None;
        }
        let all_spotlights = items
            .iter()
            .all(|item| matches!(item.kind, AnnotationKind::Spotlight { .. }));
        let mut clones = Vec::with_capacity(items.len());
        let mut new_ids = Vec::with_capacity(items.len());
        let start_num = self.effective_next_number(doc);
        let mut number = start_num;
        let mut renumbered = false;
        for mut item in items {
            if matches!(item.kind, AnnotationKind::Number { .. }) {
                renumber_copy(&mut item, &mut number);
                renumbered = true;
            }
            let id = doc.allocate_annotation_id();
            item.id = id;
            new_ids.push(id);
            clones.push(item);
        }
        if renumbered && self.next_number_override.is_some() {
            self.next_number_override = Some(number.clamp(1, 999));
        }
        let cmd = if all_spotlights {
            let index = spotlight_insert_index(&doc.annotations);
            EditCommand::InsertAnnotations {
                index,
                items: Arc::from(clones),
            }
        } else {
            EditCommand::AddAnnotations(Arc::from(clones))
        };
        history.apply(cmd, doc);
        self.selection = SelectionSet::from_ids(new_ids);
        FinishOutcome::Committed
    }

    pub fn select_all(&mut self, doc: &DocumentState, history: &mut EditHistory) -> bool {
        if doc.annotations.is_empty() {
            return false;
        }
        let changed_tool = self.tool != ToolMode::Pointer;
        self.set_tool(ToolMode::Pointer, history);
        self.selection.select_all(&doc.annotations) || changed_tool
    }

    pub fn nudge_selection(
        &mut self,
        dx: f32,
        dy: f32,
        doc: &mut DocumentState,
        history: &mut EditHistory,
    ) -> bool {
        if self.selection.is_empty()
            || self.is_pointer_gesture()
            || self.is_editing_text()
            || !dx.is_finite()
            || !dy.is_finite()
        {
            return false;
        }
        let originals: Arc<[AnnotationItem]> =
            Arc::from(self.selection.selected_items_ordered(&doc.annotations));
        if originals.is_empty() {
            return false;
        }
        let (moved, cdx, cdy) = translate_group(&originals, dx, dy, false);
        if !cdx.is_finite() || !cdy.is_finite() || (cdx.abs() < 1e-4 && cdy.abs() < 1e-4) {
            return false;
        }
        history.apply_coalesced(
            CoalesceKey::KeyboardNudge {
                selection_hash: self.selection.selection_hash(),
            },
            EditCommand::UpdateAnnotations {
                before: originals,
                after: Arc::from(moved),
            },
            doc,
        );
        true
    }

    pub fn reorder_selection(
        &mut self,
        op: ReorderOp,
        doc: &mut DocumentState,
        history: &mut EditHistory,
    ) -> bool {
        if self.selection.is_empty() {
            return false;
        }
        let Some(after_order) = reorder_annotations(&doc.annotations, &self.selection, op) else {
            return false;
        };
        let before_order: Arc<[AnnotationId]> = Arc::from(
            doc.annotations
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
        );
        history.apply(
            EditCommand::ReorderAnnotations {
                before_order,
                after_order: Arc::from(after_order),
            },
            doc,
        );
        true
    }

    pub fn apply_spatial_transform(
        &mut self,
        op: SpatialTransformOp,
        doc: &mut DocumentState,
        history: &mut EditHistory,
    ) {
        self.staged_crop = None;
        let cmd = EditCommand::build_spatial_transform(op, doc);
        history.apply(cmd, doc);
        self.selection.reconcile(&doc.annotations);
    }

    pub fn set_next_number(&mut self, value: Option<u32>) -> bool {
        let next = value.map(|n| n.clamp(1, 999));
        if self.next_number_override == next {
            return false;
        }
        self.next_number_override = next;
        true
    }

    pub fn set_crop_aspect(&mut self, aspect: CropAspect, out_w: u32, out_h: u32) -> bool {
        let changed = self.settings.crop_aspect != aspect;
        self.settings.crop_aspect = aspect;
        let Some(ratio) = aspect.ratio(out_w, out_h) else {
            return changed;
        };
        if out_w < 2 || out_h < 2 || !ratio.is_finite() || ratio <= 0.0 {
            return changed;
        }
        let ow = out_w as f32;
        let oh = out_h as f32;
        let (fit_w, fit_h) = if ow <= oh * ratio {
            (ow, ow / ratio)
        } else {
            (oh * ratio, oh)
        };
        let w = (fit_w.round() as u32).clamp(2, out_w);
        let h = (fit_h.round() as u32).clamp(2, out_h);
        let x = (out_w - w) / 2;
        let y = (out_h - h) / 2;
        let next = PixelRect::new(x, y, w, h);
        let rect_changed = self.staged_crop != Some(next);
        self.staged_crop = Some(next);
        changed || rect_changed
    }

    pub fn set_staged_crop(&mut self, rect: PixelRect, out_w: u32, out_h: u32) -> bool {
        let Some(clamped) = rect.clamp_to(out_w, out_h) else {
            return false;
        };
        if clamped.width < 2 || clamped.height < 2 {
            return false;
        }
        if self.staged_crop == Some(clamped) {
            return false;
        }
        self.staged_crop = Some(clamped);
        true
    }

    pub fn apply_resize(
        &mut self,
        target_w: u32,
        target_h: u32,
        doc: &mut DocumentState,
        history: &mut EditHistory,
    ) -> bool {
        if target_w == 0
            || target_h == 0
            || (target_w, target_h) == doc.output_dimensions()
            || validate_resize_dimensions(target_w, target_h).is_err()
        {
            return false;
        }
        self.staged_crop = None;
        let cmd = EditCommand::build_resize(target_w, target_h, doc);
        history.apply(cmd, doc);
        self.selection.reconcile(&doc.annotations);
        true
    }

    pub fn apply_staged_crop(
        &mut self,
        doc: &mut DocumentState,
        history: &mut EditHistory,
    ) -> bool {
        let Some(output_crop) = self.staged_crop.take() else {
            return false;
        };
        let (out_w, out_h) = doc.output_dimensions();
        let Some(output_crop) = output_crop.clamp_to(out_w, out_h) else {
            return false;
        };
        if output_crop.width < 2 || output_crop.height < 2 {
            return false;
        }
        let (base_w, base_h) = doc.base_dimensions();
        let Some(base_crop) =
            doc.transform
                .map_output_rect_to_base_crop(output_crop, base_w, base_h)
        else {
            return false;
        };
        let cmd = EditCommand::build_crop(base_crop, output_crop, doc);
        history.apply(cmd, doc);
        self.selection.reconcile(&doc.annotations);
        true
    }
}
