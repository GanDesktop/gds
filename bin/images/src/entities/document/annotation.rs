//! Signed-float annotation primitives, exact text bounds caching, and spatial transforms.

#[cfg(test)]
mod tests;

use std::ops::RangeInclusive;

use gds::service::image::{
    PixelRect,
    ops::{BlendMode, RasterOp, SpotlightShape, StrokeStyle, measure_text_bounds_in_family},
};

use crate::shared::geometry::{Point2, Rect2, clip_segment_to_rect};

pub const STROKE_WIDTH_RANGE: RangeInclusive<f32> = 1.0..=32.0;
pub const HIGHLIGHTER_WIDTH_RANGE: RangeInclusive<f32> = 6.0..=64.0;
pub const CORNER_RADIUS_RANGE: RangeInclusive<f32> = 0.0..=48.0;
pub const MARKER_DIAMETER_RANGE: RangeInclusive<f32> = 16.0..=160.0;
pub const FONT_SIZE_RANGE: RangeInclusive<f32> = 8.0..=160.0;
pub const MOSAIC_BLOCK_SIZE_RANGE: RangeInclusive<u32> = 2..=64;
pub const BLUR_RADIUS_RANGE: RangeInclusive<u32> = 1..=64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShapeFillMode {
    #[default]
    Outline,
    Translucent,
    Solid,
}

impl ShapeFillMode {
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Outline => "style-fill-outline",
            Self::Translucent => "style-fill-translucent",
            Self::Solid => "style-fill-solid",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextBackdrop {
    #[default]
    Plain,
    Pill,
    Outline,
}

impl TextBackdrop {
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Plain => "style-text-plain",
            Self::Pill => "style-text-pill",
            Self::Outline => "style-text-outline",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AnnotationId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpatialTransformOp {
    RotateCw,
    RotateCcw,
    FlipHorizontal,
    FlipVertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RgbaColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl RgbaColor {
    pub const RED: Self = Self::rgb(239, 68, 68);
    pub const AMBER: Self = Self::rgb(245, 158, 11);
    pub const GREEN: Self = Self::rgb(34, 197, 94);
    pub const BLUE: Self = Self::rgb(59, 130, 246);
    pub const WHITE: Self = Self::rgb(255, 255, 255);
    pub const BLACK: Self = Self::rgb(17, 24, 39);

    pub const PALETTE: [Self; 6] = [
        Self::RED,
        Self::AMBER,
        Self::GREEN,
        Self::BLUE,
        Self::WHITE,
        Self::BLACK,
    ];

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn is_light(self) -> bool {
        299 * self.r as u32 + 587 * self.g as u32 + 114 * self.b as u32 > 145_000
    }

    pub const fn to_array(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AnnotationKind {
    Rect {
        rect: Rect2,
        stroke: RgbaColor,
        stroke_width: f32,
        fill_mode: ShapeFillMode,
        stroke_style: StrokeStyle,
        corner_radius: f32,
    },
    Ellipse {
        rect: Rect2,
        stroke: RgbaColor,
        stroke_width: f32,
        fill_mode: ShapeFillMode,
        stroke_style: StrokeStyle,
    },
    Arrow {
        start: Point2,
        end: Point2,
        color: RgbaColor,
        stroke_width: f32,
        stroke_style: StrokeStyle,
    },
    Line {
        start: Point2,
        end: Point2,
        color: RgbaColor,
        stroke_width: f32,
        stroke_style: StrokeStyle,
    },
    Brush {
        points: Vec<Point2>,
        color: RgbaColor,
        stroke_width: f32,
    },
    Highlighter {
        points: Vec<Point2>,
        color: RgbaColor,
        stroke_width: f32,
        opacity: f32,
    },
    Number {
        center: Point2,
        number: u32,
        radius: f32,
        color: RgbaColor,
    },
    Text {
        family: String,
        position: Point2,
        content: String,
        color: RgbaColor,
        font_size: f32,
        backdrop: TextBackdrop,
    },
    Mosaic {
        region: Rect2,
        block_size: u32,
    },
    GaussianBlur {
        region: Rect2,
        radius: u32,
    },
    Spotlight {
        region: Rect2,
        shape: SpotlightShape,
        corner_radius: f32,
        dim_opacity: u8,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationItem {
    pub id: AnnotationId,
    pub kind: AnnotationKind,
}

/// Returns memoized SVG layout bounds for text at `position`, falling back to a minimum
/// clickable placeholder box for whitespace-only content.
pub fn measure_text_rect(position: Point2, content: &str, font_size: f32, family: &str) -> Rect2 {
    if !position.x.is_finite() || !position.y.is_finite() {
        return Rect2::new(0.0, 0.0, 0.0, 0.0);
    }
    let min_font = *FONT_SIZE_RANGE.start();
    let size = if font_size.is_finite() {
        font_size.max(min_font)
    } else {
        min_font
    };
    if content.trim().is_empty() {
        let lines = content.split('\n').count().max(1) as f32;
        return Rect2::new(position.x, position.y, size, lines * size * 1.25);
    }

    let measured = if let Some(app) = gds::app::Gds::try_current() {
        // Font discovery runs on the workspace worker. Hit testing never scans font directories.
        app.fonts()
            .ready_svg()
            .and_then(|fonts| fonts.measure_text([0., 0.], content, size, family))
    } else {
        measure_text_bounds_in_family([0., 0.], content, size, family)
    }
    .unwrap_or_else(|| {
        let lines = content.split('\n').count().max(1) as f32;
        [0., 0., size, lines * size * 1.25]
    });

    Rect2::new(
        position.x + measured[0],
        position.y + measured[1],
        measured[2],
        measured[3],
    )
}

fn shape_fill_and_stroke(
    stroke: RgbaColor,
    stroke_width: f32,
    fill_mode: ShapeFillMode,
) -> ([u8; 4], f32, Option<[u8; 4]>) {
    match fill_mode {
        ShapeFillMode::Outline => (stroke.to_array(), stroke_width, None),
        ShapeFillMode::Translucent => {
            let tint_a = if stroke.a == 0 {
                0
            } else {
                ((u32::from(stroke.a) * 64) / 255).max(1) as u8
            };
            (
                stroke.to_array(),
                stroke_width,
                Some([stroke.r, stroke.g, stroke.b, tint_a]),
            )
        }
        ShapeFillMode::Solid => ([0, 0, 0, 0], 0.0, Some(stroke.to_array())),
    }
}

fn contrasting_ink(color: RgbaColor) -> [u8; 4] {
    if color.is_light() {
        [18, 18, 18, 255]
    } else {
        [255, 255, 255, 255]
    }
}

impl AnnotationItem {
    pub fn to_raster_op(&self, canvas_w: u32, canvas_h: u32) -> Option<RasterOp> {
        match &self.kind {
            AnnotationKind::Rect {
                rect,
                stroke,
                stroke_width,
                fill_mode,
                stroke_style,
                corner_radius,
            } => {
                let norm = rect.normalized();
                let (color, sw, fill) = shape_fill_and_stroke(*stroke, *stroke_width, *fill_mode);
                Some(RasterOp::Rect {
                    x: norm.x,
                    y: norm.y,
                    width: norm.width,
                    height: norm.height,
                    color,
                    stroke_width: sw,
                    stroke_style: *stroke_style,
                    corner_radius: *corner_radius,
                    fill,
                })
            }
            AnnotationKind::Ellipse {
                rect,
                stroke,
                stroke_width,
                fill_mode,
                stroke_style,
            } => {
                let norm = rect.normalized();
                let (color, sw, fill) = shape_fill_and_stroke(*stroke, *stroke_width, *fill_mode);
                Some(RasterOp::Ellipse {
                    x: norm.x,
                    y: norm.y,
                    width: norm.width,
                    height: norm.height,
                    color,
                    stroke_width: sw,
                    stroke_style: *stroke_style,
                    fill,
                })
            }
            AnnotationKind::Arrow {
                start,
                end,
                color,
                stroke_width,
                stroke_style,
            } => Some(RasterOp::Arrow {
                start: start.to_array(),
                end: end.to_array(),
                color: color.to_array(),
                stroke_width: *stroke_width,
                stroke_style: *stroke_style,
            }),
            AnnotationKind::Line {
                start,
                end,
                color,
                stroke_width,
                stroke_style,
            } => Some(RasterOp::Line {
                start: start.to_array(),
                end: end.to_array(),
                color: color.to_array(),
                stroke_width: *stroke_width,
                stroke_style: *stroke_style,
            }),
            AnnotationKind::Brush {
                points,
                color,
                stroke_width,
            } => (!points.is_empty()).then(|| RasterOp::Polyline {
                points: points.iter().copied().map(Point2::to_array).collect(),
                color: color.to_array(),
                stroke_width: *stroke_width,
                opacity: 1.0,
                blend_mode: BlendMode::Normal,
            }),
            AnnotationKind::Highlighter {
                points,
                color,
                stroke_width,
                opacity,
            } => (!points.is_empty()).then(|| RasterOp::Polyline {
                points: points.iter().copied().map(Point2::to_array).collect(),
                color: color.to_array(),
                stroke_width: *stroke_width,
                opacity: *opacity,
                blend_mode: BlendMode::Multiply,
            }),
            AnnotationKind::Number {
                center,
                number,
                radius,
                color,
            } => Some(RasterOp::StepBadge {
                center: center.to_array(),
                number: *number,
                radius: *radius,
                fill: color.to_array(),
                text_color: contrasting_ink(*color),
            }),
            AnnotationKind::Text {
                family,
                position,
                content,
                color,
                font_size,
                backdrop,
            } => {
                let (text_color, background, outline) = match backdrop {
                    TextBackdrop::Plain => (color.to_array(), None, None),
                    TextBackdrop::Pill => (contrasting_ink(*color), Some(color.to_array()), None),
                    TextBackdrop::Outline => (
                        color.to_array(),
                        None,
                        Some((contrasting_ink(*color), (font_size * 0.14).clamp(2.0, 5.0))),
                    ),
                };
                Some(RasterOp::Text {
                    position: position.to_array(),
                    family: family.clone(),
                    content: content.clone(),
                    font_size: *font_size,
                    color: text_color,
                    background,
                    outline,
                })
            }
            AnnotationKind::Mosaic { region, block_size } => {
                let clamped = region.to_clamped_pixel_rect(canvas_w, canvas_h)?;
                Some(RasterOp::Mosaic {
                    region: clamped,
                    block_size: *block_size,
                })
            }
            AnnotationKind::GaussianBlur { region, radius } => {
                let clamped = region.to_clamped_pixel_rect(canvas_w, canvas_h)?;
                Some(RasterOp::GaussianBlur {
                    region: clamped,
                    radius: *radius,
                })
            }
            AnnotationKind::Spotlight {
                region,
                shape,
                corner_radius,
                dim_opacity,
            } => {
                let norm = region.normalized();
                Some(RasterOp::Spotlight {
                    shape: *shape,
                    x: norm.x,
                    y: norm.y,
                    width: norm.width,
                    height: norm.height,
                    corner_radius: *corner_radius,
                    dim_color: [0, 0, 0, *dim_opacity],
                })
            }
        }
    }

    /// Logical bounds used for selection outlines and resize handles.
    pub fn visual_bounds(&self) -> Rect2 {
        match &self.kind {
            AnnotationKind::Rect { rect, .. }
            | AnnotationKind::Ellipse { rect, .. }
            | AnnotationKind::Mosaic { region: rect, .. }
            | AnnotationKind::GaussianBlur { region: rect, .. }
            | AnnotationKind::Spotlight { region: rect, .. } => rect.normalized(),
            AnnotationKind::Arrow { start, end, .. } | AnnotationKind::Line { start, end, .. } => {
                let x0 = start.x.min(end.x);
                let y0 = start.y.min(end.y);
                let x1 = start.x.max(end.x);
                let y1 = start.y.max(end.y);
                Rect2::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
            }
            AnnotationKind::Brush { points, .. } | AnnotationKind::Highlighter { points, .. } => {
                let Some(&first) = points.first() else {
                    return Rect2::new(0.0, 0.0, 0.0, 0.0);
                };
                let (mut min_x, mut min_y, mut max_x, mut max_y) =
                    (first.x, first.y, first.x, first.y);
                for pt in &points[1..] {
                    min_x = min_x.min(pt.x);
                    min_y = min_y.min(pt.y);
                    max_x = max_x.max(pt.x);
                    max_y = max_y.max(pt.y);
                }
                Rect2::new(
                    min_x,
                    min_y,
                    (max_x - min_x).max(0.0),
                    (max_y - min_y).max(0.0),
                )
            }
            AnnotationKind::Number { center, radius, .. } => Rect2::new(
                center.x - radius,
                center.y - radius,
                2. * radius,
                2. * radius,
            ),
            AnnotationKind::Text {
                family,
                position,
                content,
                font_size,
                ..
            } => measure_text_rect(*position, content, *font_size, family),
        }
    }

    /// Conservative pixel-coverage bounds matching `ops::composite_ops_clipped` rasterization.
    pub fn dirty_bounds(&self) -> Rect2 {
        match &self.kind {
            AnnotationKind::Rect {
                rect,
                stroke_width,
                fill_mode,
                ..
            }
            | AnnotationKind::Ellipse {
                rect,
                stroke_width,
                fill_mode,
                ..
            } => {
                let stroke_pad = match fill_mode {
                    ShapeFillMode::Solid => 0.0,
                    ShapeFillMode::Outline | ShapeFillMode::Translucent => {
                        stroke_width.max(1.0) * 0.5
                    }
                };
                rect.normalized().expand(stroke_pad + 3.0)
            }
            AnnotationKind::Line { stroke_width, .. }
            | AnnotationKind::Brush { stroke_width, .. }
            | AnnotationKind::Highlighter { stroke_width, .. } => {
                let pad = stroke_width.max(1.0) * 0.5 + 3.0;
                self.visual_bounds().expand(pad)
            }
            AnnotationKind::Arrow {
                start,
                end,
                stroke_width,
                ..
            } => {
                let sw = stroke_width.max(1.0);
                let len = (end.x - start.x).hypot(end.y - start.y);
                let head = (sw * 3.5).clamp(10.0, 32.0).min(len * 0.85);
                let wing = head * 0.55;
                let pad = wing.max(sw * 0.5) + 3.0;
                self.visual_bounds().expand(pad)
            }
            AnnotationKind::Text {
                font_size,
                backdrop,
                ..
            } => {
                let size = font_size.max(*FONT_SIZE_RANGE.start());
                let extra = match backdrop {
                    TextBackdrop::Plain => 0.0,
                    TextBackdrop::Pill => size * 0.35 + 1.0,
                    TextBackdrop::Outline => (size * 0.14).clamp(2.0, 5.0) * 0.5 + 1.0,
                };
                self.visual_bounds().expand(5.0 + extra)
            }
            AnnotationKind::Number { .. } => self.visual_bounds().expand(5.0),
            AnnotationKind::Mosaic { region, .. } | AnnotationKind::GaussianBlur { region, .. } => {
                region.normalized().expand(1.0)
            }
            AnnotationKind::Spotlight { region, .. } => region.normalized().expand(3.0),
        }
    }

    pub fn translated(&self, dx: f32, dy: f32) -> Self {
        let kind = match &self.kind {
            AnnotationKind::Rect {
                rect,
                stroke,
                stroke_width,
                fill_mode,
                stroke_style,
                corner_radius,
            } => AnnotationKind::Rect {
                rect: Rect2::new(rect.x + dx, rect.y + dy, rect.width, rect.height),
                stroke: *stroke,
                stroke_width: *stroke_width,
                fill_mode: *fill_mode,
                stroke_style: *stroke_style,
                corner_radius: *corner_radius,
            },
            AnnotationKind::Ellipse {
                rect,
                stroke,
                stroke_width,
                fill_mode,
                stroke_style,
            } => AnnotationKind::Ellipse {
                rect: Rect2::new(rect.x + dx, rect.y + dy, rect.width, rect.height),
                stroke: *stroke,
                stroke_width: *stroke_width,
                fill_mode: *fill_mode,
                stroke_style: *stroke_style,
            },
            AnnotationKind::Arrow {
                start,
                end,
                color,
                stroke_width,
                stroke_style,
            } => AnnotationKind::Arrow {
                start: Point2::new(start.x + dx, start.y + dy),
                end: Point2::new(end.x + dx, end.y + dy),
                color: *color,
                stroke_width: *stroke_width,
                stroke_style: *stroke_style,
            },
            AnnotationKind::Line {
                start,
                end,
                color,
                stroke_width,
                stroke_style,
            } => AnnotationKind::Line {
                start: Point2::new(start.x + dx, start.y + dy),
                end: Point2::new(end.x + dx, end.y + dy),
                color: *color,
                stroke_width: *stroke_width,
                stroke_style: *stroke_style,
            },
            AnnotationKind::Brush {
                points,
                color,
                stroke_width,
            } => AnnotationKind::Brush {
                points: points
                    .iter()
                    .map(|pt| Point2::new(pt.x + dx, pt.y + dy))
                    .collect(),
                color: *color,
                stroke_width: *stroke_width,
            },
            AnnotationKind::Highlighter {
                points,
                color,
                stroke_width,
                opacity,
            } => AnnotationKind::Highlighter {
                points: points
                    .iter()
                    .map(|pt| Point2::new(pt.x + dx, pt.y + dy))
                    .collect(),
                color: *color,
                stroke_width: *stroke_width,
                opacity: *opacity,
            },
            AnnotationKind::Number {
                center,
                number,
                radius,
                color,
            } => AnnotationKind::Number {
                center: Point2::new(center.x + dx, center.y + dy),
                number: *number,
                radius: *radius,
                color: *color,
            },
            AnnotationKind::Text {
                family,
                position,
                content,
                color,
                font_size,
                backdrop,
            } => AnnotationKind::Text {
                position: Point2::new(position.x + dx, position.y + dy),
                family: family.clone(),
                content: content.clone(),
                color: *color,
                font_size: *font_size,
                backdrop: *backdrop,
            },
            AnnotationKind::Mosaic { region, block_size } => AnnotationKind::Mosaic {
                region: Rect2::new(region.x + dx, region.y + dy, region.width, region.height),
                block_size: *block_size,
            },
            AnnotationKind::GaussianBlur { region, radius } => AnnotationKind::GaussianBlur {
                region: Rect2::new(region.x + dx, region.y + dy, region.width, region.height),
                radius: *radius,
            },
            AnnotationKind::Spotlight {
                region,
                shape,
                corner_radius,
                dim_opacity,
            } => AnnotationKind::Spotlight {
                region: Rect2::new(region.x + dx, region.y + dy, region.width, region.height),
                shape: *shape,
                corner_radius: *corner_radius,
                dim_opacity: *dim_opacity,
            },
        };
        Self { id: self.id, kind }
    }

    pub fn apply_spatial_transform(
        &self,
        op: SpatialTransformOp,
        canvas_w: u32,
        canvas_h: u32,
    ) -> Self {
        let wf = canvas_w as f32;
        let hf = canvas_h as f32;
        let kind = match &self.kind {
            AnnotationKind::Rect {
                rect,
                stroke,
                stroke_width,
                fill_mode,
                stroke_style,
                corner_radius,
            } => AnnotationKind::Rect {
                rect: transform_rect(*rect, op, wf, hf),
                stroke: *stroke,
                stroke_width: *stroke_width,
                fill_mode: *fill_mode,
                stroke_style: *stroke_style,
                corner_radius: *corner_radius,
            },
            AnnotationKind::Ellipse {
                rect,
                stroke,
                stroke_width,
                fill_mode,
                stroke_style,
            } => AnnotationKind::Ellipse {
                rect: transform_rect(*rect, op, wf, hf),
                stroke: *stroke,
                stroke_width: *stroke_width,
                fill_mode: *fill_mode,
                stroke_style: *stroke_style,
            },
            AnnotationKind::Arrow {
                start,
                end,
                color,
                stroke_width,
                stroke_style,
            } => AnnotationKind::Arrow {
                start: transform_point(*start, op, wf, hf),
                end: transform_point(*end, op, wf, hf),
                color: *color,
                stroke_width: *stroke_width,
                stroke_style: *stroke_style,
            },
            AnnotationKind::Line {
                start,
                end,
                color,
                stroke_width,
                stroke_style,
            } => AnnotationKind::Line {
                start: transform_point(*start, op, wf, hf),
                end: transform_point(*end, op, wf, hf),
                color: *color,
                stroke_width: *stroke_width,
                stroke_style: *stroke_style,
            },
            AnnotationKind::Brush {
                points,
                color,
                stroke_width,
            } => AnnotationKind::Brush {
                points: points
                    .iter()
                    .map(|&pt| transform_point(pt, op, wf, hf))
                    .collect(),
                color: *color,
                stroke_width: *stroke_width,
            },
            AnnotationKind::Highlighter {
                points,
                color,
                stroke_width,
                opacity,
            } => AnnotationKind::Highlighter {
                points: points
                    .iter()
                    .map(|&pt| transform_point(pt, op, wf, hf))
                    .collect(),
                color: *color,
                stroke_width: *stroke_width,
                opacity: *opacity,
            },
            AnnotationKind::Number {
                center,
                number,
                radius,
                color,
            } => AnnotationKind::Number {
                center: transform_point(*center, op, wf, hf),
                number: *number,
                radius: *radius,
                color: *color,
            },
            AnnotationKind::Text {
                family,
                position,
                content,
                color,
                font_size,
                backdrop,
            } => {
                // Keep text upright while preserving exact group involutions via visual-center bijection.
                let bounds = measure_text_rect(*position, content, *font_size, family);
                let center = bounds.center();
                let next_center = transform_point(center, op, wf, hf);
                let next_position = Point2::new(
                    position.x + (next_center.x - center.x),
                    position.y + (next_center.y - center.y),
                );
                AnnotationKind::Text {
                    position: next_position,
                    family: family.clone(),
                    content: content.clone(),
                    color: *color,
                    font_size: *font_size,
                    backdrop: *backdrop,
                }
            }
            AnnotationKind::Mosaic { region, block_size } => AnnotationKind::Mosaic {
                region: transform_rect(*region, op, wf, hf),
                block_size: *block_size,
            },
            AnnotationKind::GaussianBlur { region, radius } => AnnotationKind::GaussianBlur {
                region: transform_rect(*region, op, wf, hf),
                radius: *radius,
            },
            AnnotationKind::Spotlight {
                region,
                shape,
                corner_radius,
                dim_opacity,
            } => AnnotationKind::Spotlight {
                region: transform_rect(*region, op, wf, hf),
                shape: *shape,
                corner_radius: *corner_radius,
                dim_opacity: *dim_opacity,
            },
        };
        Self { id: self.id, kind }
    }

    /// Scales annotation coordinates and stroke/font metrics proportionally when the canvas resizes.
    pub fn apply_scale(&self, sx: f32, sy: f32) -> Self {
        if !sx.is_finite() || !sy.is_finite() || sx <= 0.0 || sy <= 0.0 {
            return self.clone();
        }
        let uniform = (sx * sy).sqrt();
        if !uniform.is_finite() || uniform <= 0.0 {
            return self.clone();
        }
        let scale_pt = |pt: Point2| Point2::new(pt.x * sx, pt.y * sy);
        let scale_rect = |r: Rect2| Rect2::new(r.x * sx, r.y * sy, r.width * sx, r.height * sy);
        let scale_f32 = |v: f32, range: std::ops::RangeInclusive<f32>| {
            let scaled = v * uniform;
            if scaled.is_finite() {
                scaled.clamp(*range.start(), *range.end())
            } else {
                *range.end()
            }
        };
        let scale_u32 = |v: u32, range: std::ops::RangeInclusive<u32>| {
            let scaled = (v as f32 * uniform).round();
            if scaled.is_finite() {
                scaled.clamp(*range.start() as f32, *range.end() as f32) as u32
            } else {
                *range.end()
            }
        };
        let kind = match &self.kind {
            AnnotationKind::Rect {
                rect,
                stroke,
                stroke_width,
                fill_mode,
                stroke_style,
                corner_radius,
            } => AnnotationKind::Rect {
                rect: scale_rect(*rect),
                stroke: *stroke,
                stroke_width: scale_f32(*stroke_width, STROKE_WIDTH_RANGE),
                fill_mode: *fill_mode,
                stroke_style: *stroke_style,
                corner_radius: scale_f32(*corner_radius, CORNER_RADIUS_RANGE),
            },
            AnnotationKind::Ellipse {
                rect,
                stroke,
                stroke_width,
                fill_mode,
                stroke_style,
            } => AnnotationKind::Ellipse {
                rect: scale_rect(*rect),
                stroke: *stroke,
                stroke_width: scale_f32(*stroke_width, STROKE_WIDTH_RANGE),
                fill_mode: *fill_mode,
                stroke_style: *stroke_style,
            },
            AnnotationKind::Arrow {
                start,
                end,
                color,
                stroke_width,
                stroke_style,
            } => AnnotationKind::Arrow {
                start: scale_pt(*start),
                end: scale_pt(*end),
                color: *color,
                stroke_width: scale_f32(*stroke_width, STROKE_WIDTH_RANGE),
                stroke_style: *stroke_style,
            },
            AnnotationKind::Line {
                start,
                end,
                color,
                stroke_width,
                stroke_style,
            } => AnnotationKind::Line {
                start: scale_pt(*start),
                end: scale_pt(*end),
                color: *color,
                stroke_width: scale_f32(*stroke_width, STROKE_WIDTH_RANGE),
                stroke_style: *stroke_style,
            },
            AnnotationKind::Brush {
                points,
                color,
                stroke_width,
            } => AnnotationKind::Brush {
                points: points.iter().copied().map(scale_pt).collect(),
                color: *color,
                stroke_width: scale_f32(*stroke_width, STROKE_WIDTH_RANGE),
            },
            AnnotationKind::Highlighter {
                points,
                color,
                stroke_width,
                opacity,
            } => AnnotationKind::Highlighter {
                points: points.iter().copied().map(scale_pt).collect(),
                color: *color,
                stroke_width: scale_f32(*stroke_width, HIGHLIGHTER_WIDTH_RANGE),
                opacity: *opacity,
            },
            AnnotationKind::Number {
                center,
                number,
                radius,
                color,
            } => AnnotationKind::Number {
                center: scale_pt(*center),
                number: *number,
                radius: scale_f32(radius * 2.0, MARKER_DIAMETER_RANGE) * 0.5,
                color: *color,
            },
            AnnotationKind::Text {
                family,
                position,
                content,
                color,
                font_size,
                backdrop,
            } => AnnotationKind::Text {
                family: family.clone(),
                position: scale_pt(*position),
                content: content.clone(),
                color: *color,
                font_size: scale_f32(*font_size, FONT_SIZE_RANGE),
                backdrop: *backdrop,
            },
            AnnotationKind::Mosaic { region, block_size } => AnnotationKind::Mosaic {
                region: scale_rect(*region),
                block_size: scale_u32(*block_size, MOSAIC_BLOCK_SIZE_RANGE),
            },
            AnnotationKind::GaussianBlur { region, radius } => AnnotationKind::GaussianBlur {
                region: scale_rect(*region),
                radius: scale_u32(*radius, BLUR_RADIUS_RANGE),
            },
            AnnotationKind::Spotlight {
                region,
                shape,
                corner_radius,
                dim_opacity,
            } => AnnotationKind::Spotlight {
                region: scale_rect(*region),
                shape: *shape,
                corner_radius: scale_f32(*corner_radius, CORNER_RADIUS_RANGE),
                dim_opacity: *dim_opacity,
            },
        };
        Self { id: self.id, kind }
    }

    pub fn apply_crop(&self, crop: PixelRect) -> Option<Self> {
        let translated = self.translated(-(crop.x as f32), -(crop.y as f32));
        let canvas_rect = Rect2::new(0.0, 0.0, crop.width as f32, crop.height as f32);
        let visible = match &translated.kind {
            AnnotationKind::Line {
                start,
                end,
                stroke_width,
                ..
            } => {
                let pad = stroke_width.max(1.0) * 0.5 + 2.0;
                clip_segment_to_rect(*start, *end, canvas_rect.expand(pad)).is_some()
            }
            AnnotationKind::Brush {
                points,
                stroke_width,
                ..
            }
            | AnnotationKind::Highlighter {
                points,
                stroke_width,
                ..
            } => {
                let pad = stroke_width.max(1.0) * 0.5 + 2.0;
                let expanded = canvas_rect.expand(pad);
                match points.as_slice() {
                    [] => false,
                    [only] => expanded.contains(*only),
                    many => many
                        .windows(2)
                        .any(|seg| clip_segment_to_rect(seg[0], seg[1], expanded).is_some()),
                }
            }
            AnnotationKind::Arrow {
                start,
                end,
                stroke_width,
                ..
            } => {
                let sw = stroke_width.max(1.0);
                let len = (end.x - start.x).hypot(end.y - start.y);
                let head = (sw * 3.5).clamp(10.0, 32.0).min(len * 0.85);
                let pad = (head * 0.55).max(sw * 0.5) + 2.0;
                clip_segment_to_rect(*start, *end, canvas_rect.expand(pad)).is_some()
            }
            AnnotationKind::Mosaic { .. } | AnnotationKind::GaussianBlur { .. } => {
                translated.to_raster_op(crop.width, crop.height).is_some()
            }
            AnnotationKind::Rect { .. }
            | AnnotationKind::Ellipse { .. }
            | AnnotationKind::Spotlight { .. } => {
                translated.dirty_bounds().intersect(canvas_rect).is_some()
            }
            AnnotationKind::Number { .. } | AnnotationKind::Text { .. } => {
                translated.visual_bounds().intersect(canvas_rect).is_some()
            }
        };
        visible.then_some(translated)
    }

    pub const fn color(&self) -> Option<RgbaColor> {
        match &self.kind {
            AnnotationKind::Rect { stroke, .. } | AnnotationKind::Ellipse { stroke, .. } => {
                Some(*stroke)
            }
            AnnotationKind::Arrow { color, .. }
            | AnnotationKind::Line { color, .. }
            | AnnotationKind::Brush { color, .. }
            | AnnotationKind::Highlighter { color, .. }
            | AnnotationKind::Number { color, .. }
            | AnnotationKind::Text { color, .. } => Some(*color),
            AnnotationKind::Mosaic { .. }
            | AnnotationKind::GaussianBlur { .. }
            | AnnotationKind::Spotlight { .. } => None,
        }
    }

    pub fn with_color(&self, next_color: RgbaColor) -> Option<Self> {
        self.color()?;
        let mut updated = self.clone();
        match &mut updated.kind {
            AnnotationKind::Rect { stroke, .. } | AnnotationKind::Ellipse { stroke, .. } => {
                *stroke = next_color;
            }
            AnnotationKind::Arrow { color, .. }
            | AnnotationKind::Line { color, .. }
            | AnnotationKind::Brush { color, .. }
            | AnnotationKind::Highlighter { color, .. }
            | AnnotationKind::Number { color, .. }
            | AnnotationKind::Text { color, .. } => {
                *color = next_color;
            }
            AnnotationKind::Mosaic { .. }
            | AnnotationKind::GaussianBlur { .. }
            | AnnotationKind::Spotlight { .. } => return None,
        }
        Some(updated)
    }

    pub const fn stroke_width(&self) -> Option<f32> {
        match &self.kind {
            AnnotationKind::Rect {
                stroke_width,
                fill_mode: ShapeFillMode::Outline | ShapeFillMode::Translucent,
                ..
            }
            | AnnotationKind::Ellipse {
                stroke_width,
                fill_mode: ShapeFillMode::Outline | ShapeFillMode::Translucent,
                ..
            }
            | AnnotationKind::Arrow { stroke_width, .. }
            | AnnotationKind::Line { stroke_width, .. }
            | AnnotationKind::Brush { stroke_width, .. } => Some(*stroke_width),
            AnnotationKind::Rect { .. }
            | AnnotationKind::Ellipse { .. }
            | AnnotationKind::Highlighter { .. }
            | AnnotationKind::Number { .. }
            | AnnotationKind::Text { .. }
            | AnnotationKind::Mosaic { .. }
            | AnnotationKind::GaussianBlur { .. }
            | AnnotationKind::Spotlight { .. } => None,
        }
    }

    pub fn with_stroke_width(&self, next_width: f32) -> Option<Self> {
        self.stroke_width()?;
        let mut updated = self.clone();
        match &mut updated.kind {
            AnnotationKind::Rect { stroke_width, .. }
            | AnnotationKind::Ellipse { stroke_width, .. }
            | AnnotationKind::Arrow { stroke_width, .. }
            | AnnotationKind::Line { stroke_width, .. }
            | AnnotationKind::Brush { stroke_width, .. } => {
                *stroke_width = next_width;
            }
            AnnotationKind::Highlighter { .. }
            | AnnotationKind::Number { .. }
            | AnnotationKind::Text { .. }
            | AnnotationKind::Mosaic { .. }
            | AnnotationKind::GaussianBlur { .. }
            | AnnotationKind::Spotlight { .. } => return None,
        }
        Some(updated)
    }

    pub const fn highlighter_width(&self) -> Option<f32> {
        match &self.kind {
            AnnotationKind::Highlighter { stroke_width, .. } => Some(*stroke_width),
            _ => None,
        }
    }

    pub fn with_highlighter_width(&self, next_width: f32) -> Option<Self> {
        self.highlighter_width()?;
        let mut updated = self.clone();
        let AnnotationKind::Highlighter { stroke_width, .. } = &mut updated.kind else {
            return None;
        };
        *stroke_width = next_width.clamp(
            *HIGHLIGHTER_WIDTH_RANGE.start(),
            *HIGHLIGHTER_WIDTH_RANGE.end(),
        );
        Some(updated)
    }

    pub const fn shape_fill_mode(&self) -> Option<ShapeFillMode> {
        match &self.kind {
            AnnotationKind::Rect { fill_mode, .. } | AnnotationKind::Ellipse { fill_mode, .. } => {
                Some(*fill_mode)
            }
            _ => None,
        }
    }

    pub fn with_shape_fill_mode(&self, next: ShapeFillMode) -> Option<Self> {
        self.shape_fill_mode()?;
        let mut updated = self.clone();
        match &mut updated.kind {
            AnnotationKind::Rect { fill_mode, .. } | AnnotationKind::Ellipse { fill_mode, .. } => {
                *fill_mode = next;
                Some(updated)
            }
            _ => None,
        }
    }

    pub const fn stroke_style(&self) -> Option<StrokeStyle> {
        match &self.kind {
            AnnotationKind::Rect {
                stroke_style,
                fill_mode: ShapeFillMode::Outline | ShapeFillMode::Translucent,
                ..
            }
            | AnnotationKind::Ellipse {
                stroke_style,
                fill_mode: ShapeFillMode::Outline | ShapeFillMode::Translucent,
                ..
            }
            | AnnotationKind::Arrow { stroke_style, .. }
            | AnnotationKind::Line { stroke_style, .. } => Some(*stroke_style),
            _ => None,
        }
    }

    pub fn with_stroke_style(&self, next: StrokeStyle) -> Option<Self> {
        self.stroke_style()?;
        let mut updated = self.clone();
        match &mut updated.kind {
            AnnotationKind::Rect { stroke_style, .. }
            | AnnotationKind::Ellipse { stroke_style, .. }
            | AnnotationKind::Arrow { stroke_style, .. }
            | AnnotationKind::Line { stroke_style, .. } => {
                *stroke_style = next;
                Some(updated)
            }
            _ => None,
        }
    }

    pub const fn corner_radius(&self) -> Option<f32> {
        match &self.kind {
            AnnotationKind::Rect { corner_radius, .. }
            | AnnotationKind::Spotlight {
                shape: SpotlightShape::Rect,
                corner_radius,
                ..
            } => Some(*corner_radius),
            _ => None,
        }
    }

    pub fn with_corner_radius(&self, next: f32) -> Option<Self> {
        self.corner_radius()?;
        let clamped = next.clamp(*CORNER_RADIUS_RANGE.start(), *CORNER_RADIUS_RANGE.end());
        let mut updated = self.clone();
        match &mut updated.kind {
            AnnotationKind::Rect { corner_radius, .. }
            | AnnotationKind::Spotlight {
                shape: SpotlightShape::Rect,
                corner_radius,
                ..
            } => {
                *corner_radius = clamped;
                Some(updated)
            }
            _ => None,
        }
    }

    pub const fn text_backdrop(&self) -> Option<TextBackdrop> {
        match &self.kind {
            AnnotationKind::Text { backdrop, .. } => Some(*backdrop),
            _ => None,
        }
    }

    pub fn with_text_backdrop(&self, next: TextBackdrop) -> Option<Self> {
        self.text_backdrop()?;
        let mut updated = self.clone();
        let AnnotationKind::Text { backdrop, .. } = &mut updated.kind else {
            return None;
        };
        *backdrop = next;
        Some(updated)
    }

    pub const fn spotlight_shape(&self) -> Option<SpotlightShape> {
        match &self.kind {
            AnnotationKind::Spotlight { shape, .. } => Some(*shape),
            _ => None,
        }
    }

    pub fn with_spotlight_shape(&self, next: SpotlightShape) -> Option<Self> {
        self.spotlight_shape()?;
        let mut updated = self.clone();
        let AnnotationKind::Spotlight { shape, .. } = &mut updated.kind else {
            return None;
        };
        *shape = next;
        Some(updated)
    }

    pub const fn spotlight_opacity(&self) -> Option<u8> {
        match &self.kind {
            AnnotationKind::Spotlight { dim_opacity, .. } => Some(*dim_opacity),
            _ => None,
        }
    }

    pub fn with_spotlight_opacity(&self, next: u8) -> Option<Self> {
        self.spotlight_opacity()?;
        let mut updated = self.clone();
        let AnnotationKind::Spotlight { dim_opacity, .. } = &mut updated.kind else {
            return None;
        };
        *dim_opacity = next;
        Some(updated)
    }

    pub const fn marker_number(&self) -> Option<u32> {
        match &self.kind {
            AnnotationKind::Number { number, .. } => Some(*number),
            _ => None,
        }
    }

    pub fn with_marker_number(&self, next: u32) -> Option<Self> {
        self.marker_number()?;
        let mut updated = self.clone();
        let AnnotationKind::Number { number, .. } = &mut updated.kind else {
            return None;
        };
        *number = next.clamp(1, 999);
        Some(updated)
    }

    pub const fn marker_diameter(&self) -> Option<f32> {
        match self.kind {
            AnnotationKind::Number { radius, .. } => Some(radius * 2.),
            _ => None,
        }
    }

    pub fn with_marker_diameter(&self, diameter: f32) -> Option<Self> {
        self.marker_diameter()?;
        let mut item = self.clone();
        let AnnotationKind::Number { radius, .. } = &mut item.kind else {
            return None;
        };
        *radius = diameter * 0.5;
        Some(item)
    }

    pub fn font_family(&self) -> Option<String> {
        match &self.kind {
            AnnotationKind::Text { family, .. } => Some(family.clone()),
            _ => None,
        }
    }

    pub fn with_font_family(&self, next: &str) -> Option<Self> {
        if !matches!(self.kind, AnnotationKind::Text { .. }) {
            return None;
        }
        let mut item = self.clone();
        let AnnotationKind::Text { family, .. } = &mut item.kind else {
            return None;
        };
        *family = next.to_owned();
        Some(item)
    }
    pub const fn font_size(&self) -> Option<f32> {
        match &self.kind {
            AnnotationKind::Text { font_size, .. } => Some(*font_size),
            _ => None,
        }
    }

    pub fn with_font_size(&self, next_size: f32) -> Option<Self> {
        self.font_size()?;
        let mut updated = self.clone();
        match &mut updated.kind {
            AnnotationKind::Text { font_size, .. } => {
                *font_size = next_size;
                Some(updated)
            }
            _ => None,
        }
    }

    pub const fn mosaic_block_size(&self) -> Option<u32> {
        match &self.kind {
            AnnotationKind::Mosaic { block_size, .. } => Some(*block_size),
            _ => None,
        }
    }

    pub fn with_mosaic_block_size(&self, next_block_size: u32) -> Option<Self> {
        self.mosaic_block_size()?;
        let mut updated = self.clone();
        match &mut updated.kind {
            AnnotationKind::Mosaic { block_size, .. } => {
                *block_size = next_block_size;
                Some(updated)
            }
            _ => None,
        }
    }

    pub const fn blur_radius(&self) -> Option<u32> {
        match &self.kind {
            AnnotationKind::GaussianBlur { radius, .. } => Some(*radius),
            _ => None,
        }
    }

    pub fn with_blur_radius(&self, next_radius: u32) -> Option<Self> {
        self.blur_radius()?;
        let mut updated = self.clone();
        match &mut updated.kind {
            AnnotationKind::GaussianBlur { radius, .. } => {
                *radius = next_radius;
                Some(updated)
            }
            _ => None,
        }
    }
}

fn transform_point(pt: Point2, op: SpatialTransformOp, w: f32, h: f32) -> Point2 {
    match op {
        SpatialTransformOp::RotateCw => Point2::new(h - pt.y, pt.x),
        SpatialTransformOp::RotateCcw => Point2::new(pt.y, w - pt.x),
        SpatialTransformOp::FlipHorizontal => Point2::new(w - pt.x, pt.y),
        SpatialTransformOp::FlipVertical => Point2::new(pt.x, h - pt.y),
    }
}

fn transform_rect(rect: Rect2, op: SpatialTransformOp, w: f32, h: f32) -> Rect2 {
    let n = rect.normalized();
    let p0 = transform_point(Point2::new(n.x, n.y), op, w, h);
    let p1 = transform_point(Point2::new(n.right(), n.bottom()), op, w, h);
    let x0 = p0.x.min(p1.x);
    let y0 = p0.y.min(p1.y);
    let x1 = p0.x.max(p1.x);
    let y1 = p0.y.max(p1.y);
    Rect2::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}
