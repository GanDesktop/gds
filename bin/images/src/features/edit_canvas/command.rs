//! Reversible spatial and annotation editing commands.

use std::sync::Arc;

use gds::service::image::{PixelRect, ops::TransformSpec};

use crate::entities::document::{AnnotationId, AnnotationItem, DocumentState, SpatialTransformOp};

/// Reversible image transform or annotation mutation stored on [`super::EditHistory`].
#[derive(Clone, Debug, PartialEq)]
pub enum EditCommand {
    SpatialTransform {
        before_spec: TransformSpec,
        after_spec: TransformSpec,
        before_annotations: Arc<[AnnotationItem]>,
        after_annotations: Arc<[AnnotationItem]>,
    },
    SetCrop {
        before_spec: TransformSpec,
        after_spec: TransformSpec,
        before_annotations: Arc<[AnnotationItem]>,
        after_annotations: Arc<[AnnotationItem]>,
    },
    SetResize {
        before_spec: TransformSpec,
        after_spec: TransformSpec,
        before_annotations: Arc<[AnnotationItem]>,
        after_annotations: Arc<[AnnotationItem]>,
    },
    AddAnnotations(Arc<[AnnotationItem]>),
    InsertAnnotations {
        index: usize,
        items: Arc<[AnnotationItem]>,
    },
    UpdateAnnotations {
        before: Arc<[AnnotationItem]>,
        after: Arc<[AnnotationItem]>,
    },
    RemoveAnnotations {
        /// Stored in ascending original index order so undo re-inserts low-to-high cleanly.
        removed: Arc<[(usize, AnnotationItem)]>,
    },
    ReorderAnnotations {
        before_order: Arc<[AnnotationId]>,
        after_order: Arc<[AnnotationId]>,
    },
}

impl EditCommand {
    pub fn build_spatial_transform(op: SpatialTransformOp, doc: &DocumentState) -> Self {
        let (out_w, out_h) = doc.output_dimensions();
        let before_spec = doc.transform.spec;
        let after_spec = doc.transform.apply_spatial_transform(op).spec;
        let before_annotations: Arc<[AnnotationItem]> = Arc::from(doc.annotations.as_slice());
        let after_vec: Vec<AnnotationItem> = doc
            .annotations
            .iter()
            .map(|item| item.apply_spatial_transform(op, out_w, out_h))
            .collect();
        let after_annotations: Arc<[AnnotationItem]> = Arc::from(after_vec);
        Self::SpatialTransform {
            before_spec,
            after_spec,
            before_annotations,
            after_annotations,
        }
    }

    pub fn build_crop(base_crop: PixelRect, output_crop: PixelRect, doc: &DocumentState) -> Self {
        let before_spec = doc.transform.spec;
        let mut after_spec = before_spec;
        after_spec.crop = Some(base_crop);
        if after_spec.resize.is_some() {
            let natural = if after_spec.rotation.swaps_axes() {
                (base_crop.height, base_crop.width)
            } else {
                (base_crop.width, base_crop.height)
            };
            let target = (output_crop.width, output_crop.height);
            after_spec.resize = (target != natural).then_some(target);
        }
        let before_annotations: Arc<[AnnotationItem]> = Arc::from(doc.annotations.as_slice());
        let after_vec: Vec<AnnotationItem> = doc
            .annotations
            .iter()
            .filter_map(|item| item.apply_crop(output_crop))
            .collect();
        let after_annotations: Arc<[AnnotationItem]> = Arc::from(after_vec);
        Self::SetCrop {
            before_spec,
            after_spec,
            before_annotations,
            after_annotations,
        }
    }

    pub fn build_resize(target_w: u32, target_h: u32, doc: &DocumentState) -> Self {
        let (old_w, old_h) = doc.output_dimensions();
        let (base_w, base_h) = doc.base_dimensions();
        let before_spec = doc.transform.spec;
        let (cropped_w, cropped_h) = before_spec
            .crop
            .map_or((base_w, base_h), |crop| (crop.width, crop.height));
        let natural = if before_spec.rotation.swaps_axes() {
            (cropped_h, cropped_w)
        } else {
            (cropped_w, cropped_h)
        };
        let mut after_spec = before_spec;
        after_spec.resize = ((target_w, target_h) != natural).then_some((target_w, target_h));
        let sx = target_w as f32 / old_w.max(1) as f32;
        let sy = target_h as f32 / old_h.max(1) as f32;
        let before_annotations: Arc<[AnnotationItem]> = Arc::from(doc.annotations.as_slice());
        let after_vec: Vec<AnnotationItem> = doc
            .annotations
            .iter()
            .map(|item| item.apply_scale(sx, sy))
            .collect();
        let after_annotations: Arc<[AnnotationItem]> = Arc::from(after_vec);
        Self::SetResize {
            before_spec,
            after_spec,
            before_annotations,
            after_annotations,
        }
    }

    pub fn apply(&self, doc: &mut DocumentState) {
        match self {
            Self::SpatialTransform {
                after_spec,
                after_annotations,
                ..
            }
            | Self::SetCrop {
                after_spec,
                after_annotations,
                ..
            }
            | Self::SetResize {
                after_spec,
                after_annotations,
                ..
            } => {
                doc.transform.spec = *after_spec;
                doc.annotations = after_annotations.to_vec();
            }
            Self::AddAnnotations(items) => {
                doc.annotations.extend(items.iter().cloned());
            }
            Self::InsertAnnotations { index, items } => {
                let pos = (*index).min(doc.annotations.len());
                doc.annotations.splice(pos..pos, items.iter().cloned());
            }
            Self::UpdateAnnotations { after, .. } => {
                apply_item_updates(&mut doc.annotations, after);
            }
            Self::RemoveAnnotations { removed } => {
                doc.annotations
                    .retain(|item| !removed.iter().any(|(_, entry)| entry.id == item.id));
            }
            Self::ReorderAnnotations { after_order, .. } => {
                reorder_by_ids(&mut doc.annotations, after_order);
            }
        }
        doc.bump_revision();
    }

    pub fn undo(&self, doc: &mut DocumentState) {
        match self {
            Self::SpatialTransform {
                before_spec,
                before_annotations,
                ..
            }
            | Self::SetCrop {
                before_spec,
                before_annotations,
                ..
            }
            | Self::SetResize {
                before_spec,
                before_annotations,
                ..
            } => {
                doc.transform.spec = *before_spec;
                doc.annotations = before_annotations.to_vec();
            }
            Self::AddAnnotations(items) | Self::InsertAnnotations { items, .. } => {
                doc.annotations
                    .retain(|entry| !items.iter().any(|added| added.id == entry.id));
            }
            Self::UpdateAnnotations { before, .. } => {
                apply_item_updates(&mut doc.annotations, before);
            }
            Self::RemoveAnnotations { removed } => {
                for (idx, item) in removed.iter() {
                    let pos = (*idx).min(doc.annotations.len());
                    doc.annotations.insert(pos, item.clone());
                }
            }
            Self::ReorderAnnotations { before_order, .. } => {
                reorder_by_ids(&mut doc.annotations, before_order);
            }
        }
        doc.bump_revision();
    }
}

fn apply_item_updates(annotations: &mut [AnnotationItem], updates: &[AnnotationItem]) {
    for replacement in updates {
        if let Some(slot) = annotations
            .iter_mut()
            .find(|entry| entry.id == replacement.id)
        {
            *slot = replacement.clone();
        }
    }
}

fn reorder_by_ids(annotations: &mut Vec<AnnotationItem>, target_order: &[AnnotationId]) {
    let mut existing = std::mem::take(annotations);
    annotations.reserve(existing.len());
    for &id in target_order {
        if let Some(pos) = existing.iter().position(|item| item.id == id) {
            annotations.push(existing.remove(pos));
        }
    }
    annotations.extend(existing);
}
