//! Document state, non-destructive spatial transforms, annotations, and zgui display cache.

mod annotation;
mod cache;
mod model;
mod transform;

pub use annotation::{
    AnnotationId, AnnotationItem, AnnotationKind, BLUR_RADIUS_RANGE, CORNER_RADIUS_RANGE,
    FONT_SIZE_RANGE, HIGHLIGHTER_WIDTH_RANGE, MARKER_DIAMETER_RANGE, MOSAIC_BLOCK_SIZE_RANGE,
    RgbaColor, STROKE_WIDTH_RANGE, ShapeFillMode, SpatialTransformOp, TextBackdrop,
    measure_text_rect,
};
pub use cache::{
    CompleteComposite, GesturePrepareInput, GestureSession, PreparedPayload, PreparedTextures,
    build_render_textures, display_tiles,
};
pub use model::DocumentState;
pub use transform::TransformState;
