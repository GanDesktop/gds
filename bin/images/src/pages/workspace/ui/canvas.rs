//! Pixel presentation, pointer capture and asynchronous gesture composition.

use super::*;
use crate::{
    entities::document::{AnnotationKind, RgbaColor},
    features::edit_canvas::{
        ActiveInteraction, FinishOutcome, HandleKind, HoverTarget, PointerDownInput,
        PointerDownOutcome, PointerModifiers, PointerMoveOutcome, ToolFsm, ToolMode,
        handles_for_item, hover_test_canvas,
    },
    shared::{clipboard, geometry::Rect2},
};
use gds::ui::SpinnerProps;
use zgui::{
    geom::{Css, CssPx, Point},
    view::{Either, events},
    vocab::{Modifiers, PointerButton, Role},
};

mod render;
mod tile;
pub(super) use render::Compositor;

const MIN_SCALE_FACTOR: f32 = 0.01;
const DOUBLE_CLICK_MAX_MS: u128 = 400;
const DOUBLE_CLICK_MAX_DISTANCE_PX: f32 = 4.0;
const WHEEL_LINE_PX: f32 = 32.0;
const WHEEL_ZOOM_SENSITIVITY: f32 = 0.005;
const CHECKERBOARD_TILE_PX: f32 = 12.0;
const HANDLE_SIZE_PX: f32 = 6.0;
const OVERLAY_HANDLE_MARGIN_PX: f32 = 8.0;

enum PointerUpOutcome {
    None,
    PanEnded,
    OverlayOnly,
    NeedsRender,
}

fn sample_canvas_rgba(state: &State, img_pt: Point2) -> Option<(u32, u32, RgbaColor)> {
    let doc = state.doc.as_ref()?;
    let (out_w, out_h) = doc.output_dimensions();
    if out_w == 0
        || out_h == 0
        || !img_pt.x.is_finite()
        || !img_pt.y.is_finite()
        || img_pt.x < 0.0
        || img_pt.y < 0.0
        || img_pt.x >= out_w as f32
        || img_pt.y >= out_h as f32
    {
        return None;
    }
    let px = (img_pt.x.floor() as u32).min(out_w - 1);
    let py = (img_pt.y.floor() as u32).min(out_h - 1);
    let sample_frame = |frame: &PreparedPayload| {
        let fx = ((img_pt.x / out_w as f32) * frame.width as f32)
            .floor()
            .clamp(0.0, (frame.width - 1) as f32) as u32;
        let fy = ((img_pt.y / out_h as f32) * frame.height as f32)
            .floor()
            .clamp(0.0, (frame.height - 1) as f32) as u32;
        frame
            .tiles
            .iter()
            .find(|(spec, _)| {
                fx >= spec.x
                    && fx < spec.x + spec.width
                    && fy >= spec.y
                    && fy < spec.y + spec.height
            })
            .map(|(spec, tile)| tile.get_pixel(fx - spec.x, fy - spec.y).0)
    };
    let prefer_zoomed_svg_frame = doc.format() == gds::service::image::source::Format::Svg
        && !doc.has_unbaked_ops()
        && state
            .frame
            .as_ref()
            .is_some_and(|f| f.width > 0 && f.height > 0 && (f.width, f.height) != (out_w, out_h));
    let raw = if prefer_zoomed_svg_frame
        && let Some(frame) = state.frame.as_ref()
        && let Some(pixel) = sample_frame(frame)
    {
        Some(pixel)
    } else if let Some(complete) = doc
        .cache
        .complete_at(doc.edit_revision)
        .filter(|img| img.dimensions() == (out_w, out_h))
    {
        Some(complete.get_pixel(px, py).0)
    } else if !doc.has_unbaked_ops() && doc.active_frame_rgba().dimensions() == (out_w, out_h) {
        Some(doc.active_frame_rgba().get_pixel(px, py).0)
    } else if let Some(frame) = state.frame.as_ref().filter(|f| f.width > 0 && f.height > 0) {
        sample_frame(frame)
    } else {
        None
    }?;
    Some((
        px,
        py,
        RgbaColor {
            r: raw[0],
            g: raw[1],
            b: raw[2],
            a: raw[3],
        },
    ))
}

fn format_hex_rgb(color: RgbaColor) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b)
}

impl Page {
    fn point(self, pos: Point<CssPx, Css>) -> Point2 {
        let node = self.window().viewport;
        let offset = node.window_bounds().map(|b| b.origin).unwrap_or_default();
        let scale = node.scale().max(MIN_SCALE_FACTOR);
        Point2::new(pos.x.0 - offset.x.0 / scale, pos.y.0 - offset.y.0 / scale)
    }

    fn down(self, pt: Point2, mods: Modifiers, button: Option<PointerButton>, double: bool) {
        self.flush_text();
        self.focus();
        if button == Some(PointerButton::Primary)
            && self.read(|s| {
                s.tool.tool == ToolMode::Eyedropper
                    && s.doc.as_ref().is_some_and(DocumentState::supports_editing)
            })
        {
            let picked = self.change(|s| {
                let img_pt = s.transform.viewport_to_image(pt);
                let (_, _, color) = sample_canvas_rgba(s, img_pt)?;
                let opaque = RgbaColor::rgb(color.r, color.g, color.b);
                s.tool.settings.color = opaque;
                Some(opaque)
            });
            if let Some(color) = picked {
                let hex = format_hex_rgb(color);
                if clipboard::write_text(hex.clone()) {
                    self.notice(gds::t_untracked!("toast-eyedropper-copied", hex = hex));
                }
                self.changed();
            }
            return;
        }
        let outcome = self.change(|s| {
            let doc = s.doc.as_ref()?;
            if button == Some(PointerButton::Middle) || s.tool.tool == ToolMode::Pan {
                s.pan = Some(pt);
                return None;
            }
            if !doc.supports_editing() {
                return None;
            }
            s.gesture += 1;
            Some(s.tool.on_pointer_down(
                doc,
                &mut s.history,
                PointerDownInput {
                    vp_pt: pt,
                    img_pt: s.transform.viewport_to_image(pt),
                    scale: s.transform.scale,
                    modifiers: modifiers(mods),
                    click_count: if double { 2 } else { 1 },
                },
            ))
        });
        match outcome {
            Some(PointerDownOutcome::OpenTextEditor { initial_text }) => {
                self.open_text_editor(initial_text);
            }
            Some(PointerDownOutcome::NeedsTransientPreview) => {
                self.render();
            }
            Some(PointerDownOutcome::None | PointerDownOutcome::SelectionChanged) | None => {}
        }
        self.changed();
        self.repaint();
    }

    fn moved(self, pt: Point2, mods: Modifiers) {
        let outcome = self.change(|s| {
            if let Some(last) = s.pan {
                s.pan = Some(pt);
                s.transform.pan_by(pt.x - last.x, pt.y - last.y);
                return PointerMoveOutcome::ChromeOnly;
            }
            let Some(doc) = &s.doc else {
                return PointerMoveOutcome::None;
            };
            s.tool
                .on_pointer_move(doc, pt, s.transform.viewport_to_image(pt), modifiers(mods))
        });
        match outcome {
            PointerMoveOutcome::NeedsTransientPreview { .. } => {
                self.window().overlay.update(|v| *v += 1);
                self.render();
            }
            PointerMoveOutcome::ChromeOnly if self.read(|s| s.pan.is_some()) => self.repaint(),
            PointerMoveOutcome::ChromeOnly => self.window().overlay.update(|v| *v += 1),
            PointerMoveOutcome::None => {}
        }
    }

    fn up(self, pt: Point2, mods: Modifiers) {
        let outcome = self.change(|s| {
            if s.pan.take().is_some() {
                return PointerUpOutcome::PanEnded;
            }
            let Some(doc) = &mut s.doc else {
                return PointerUpOutcome::None;
            };
            if !s.tool.is_pointer_gesture() {
                return PointerUpOutcome::None;
            }
            s.tool
                .on_pointer_move(doc, pt, s.transform.viewport_to_image(pt), modifiers(mods));
            let had_preview = s.preview_objects.is_some();
            let finish = s.tool.on_pointer_up(doc, &mut s.history, s.transform.scale);
            s.gesture += 1;
            match finish {
                FinishOutcome::Committed => PointerUpOutcome::NeedsRender,
                FinishOutcome::None if had_preview => PointerUpOutcome::NeedsRender,
                FinishOutcome::SelectionChanged
                | FinishOutcome::CropStaged(_)
                | FinishOutcome::None => PointerUpOutcome::OverlayOnly,
            }
        });
        match outcome {
            PointerUpOutcome::None => {}
            PointerUpOutcome::PanEnded => self.changed(),
            PointerUpOutcome::OverlayOnly => {
                self.changed();
                self.repaint();
            }
            PointerUpOutcome::NeedsRender => {
                self.render();
                self.changed();
                self.repaint();
            }
        }
    }

    pub(super) fn flush_text(self) {
        let Some(value) = self.text_editor_value() else {
            return;
        };
        self.change(|s| {
            if let Some(doc) = &mut s.doc {
                s.tool.commit_text_draft(&value, doc, &mut s.history);
            }
            s.gesture += 1;
        });
        self.close_text_editor();
        self.render();
        self.changed();
    }
}

fn cursor_at(page: Page, target: HoverTarget) -> &'static str {
    page.read(|s| {
        if s.doc.is_none() {
            return "default";
        }
        if s.pan.is_some() {
            return "grabbing";
        }
        match target {
            HoverTarget::Handle { handle, .. } => match handle {
                HandleKind::N | HandleKind::S => "ns-resize",
                HandleKind::E | HandleKind::W => "ew-resize",
                HandleKind::Ne | HandleKind::Sw => "nesw-resize",
                HandleKind::Nw | HandleKind::Se => "nwse-resize",
                HandleKind::LineStart | HandleKind::LineEnd => "crosshair",
            },
            HoverTarget::Body { .. } => "move",
            HoverTarget::None => match s.tool.tool {
                ToolMode::Pan => "grab",
                ToolMode::Text => "text",
                ToolMode::Pointer => "default",
                _ => "crosshair",
            },
        }
    })
}

fn modifiers(mods: Modifiers) -> PointerModifiers {
    PointerModifiers {
        shift: mods.shift(),
        alt: mods.alt(),
        ctrl: mods.primary(),
    }
}

fn px(value: f32) -> String {
    format!("{value}px")
}

fn outline_box(rect: Rect2, class: &'static str) -> impl IntoView {
    view! {
        box(
            class = class,
            style:left = px(rect.x),
            style:top = px(rect.y),
            style:width = px(rect.width),
            style:height = px(rect.height),
        )
    }
}

fn outline(rect: Rect2, class: &'static str) -> AnyView {
    AnyView::new(outline_box(rect, class))
}

/// Draw two paths for the visible part of the image, regardless of its zoomed dimensions.
fn checkerboard(page: Page) -> AnyView {
    use zgui::canvas::{Brush, ShapeBuilder};
    use zgui::elements::kurbo::{BezPath, Rect, Shape};

    let prefs = page.window().prefs.state();
    let image_rect = Memo::new(move |_| {
        page.window().paint.track();
        page.read(|s| {
            let doc = s.doc.as_ref()?;
            let (w, h) = doc.output_dimensions();
            doc.decoded.metadata.technical.has_alpha.then(|| {
                s.transform
                    .image_rect_to_viewport(Rect2::new(0.0, 0.0, w as f32, h as f32))
            })
        })
    });
    AnyView::new(
        zgui::elements::canvas()
            .class("images-checker")
            .draw(move |cx| {
                if !prefs.with(|s| s.checkerboard_backdrop) {
                    return;
                }
                let Some(image) = image_rect.get() else {
                    return;
                };
                let Some(area) =
                    image.intersect(Rect2::new(0.0, 0.0, cx.size.width.0, cx.size.height.0))
                else {
                    return;
                };
                let palette = Gds::current().appearance().theme().colors();
                let rect = |r: Rect2| {
                    Rect::new(r.x.into(), r.y.into(), r.right().into(), r.bottom().into())
                };
                cx.scene.push(
                    ShapeBuilder::new(rect(area).to_path(0.1))
                        .fill(Brush::Solid(palette.surface_container_lowest))
                        .build(),
                );
                let mut squares = BezPath::new();
                let x0 = ((area.x - image.x) / CHECKERBOARD_TILE_PX).floor() as i32;
                let y0 = ((area.y - image.y) / CHECKERBOARD_TILE_PX).floor() as i32;
                let x1 = ((area.right() - image.x) / CHECKERBOARD_TILE_PX).ceil() as i32;
                let y1 = ((area.bottom() - image.y) / CHECKERBOARD_TILE_PX).ceil() as i32;
                for row in y0..y1 {
                    for col in (x0 + (row + x0).rem_euclid(2)..x1).step_by(2) {
                        let square = Rect2::new(
                            image.x + col as f32 * CHECKERBOARD_TILE_PX,
                            image.y + row as f32 * CHECKERBOARD_TILE_PX,
                            CHECKERBOARD_TILE_PX,
                            CHECKERBOARD_TILE_PX,
                        );
                        if let Some(r) = square.intersect(area) {
                            squares.extend(rect(r).path_elements(0.1));
                        }
                    }
                }
                cx.scene.push(
                    ShapeBuilder::new(squares)
                        .fill(Brush::Solid(palette.surface_container_highest))
                        .build(),
                );
            }),
    )
}

fn image_tiles(page: Page, surfaces: &RefCell<tile::Tiles>) -> Vec<AnyView> {
    page.window().paint.track();
    let size = page.window().size.get();
    let viewport = Rect2::new(0.0, 0.0, size.width, size.height);
    page.read(|s| {
        let mut views = Vec::new();
        let mut surfaces = surfaces.borrow_mut();
        surfaces.resize(s.frame.as_ref().map_or(0, |frame| frame.tiles.len()));
        let Some(doc) = &s.doc else {
            return views;
        };
        let Some(frame) = &s.frame else {
            return views;
        };
        if frame.width == 0 || frame.height == 0 {
            return views;
        }
        let tf = s.transform;
        let (width, height) = doc.output_dimensions();
        let sx = tf.scale * width as f32 / frame.width as f32;
        let sy = tf.scale * height as f32 / frame.height as f32;
        for (index, (tile, image)) in frame.tiles.iter().enumerate() {
            let rect = Rect2::new(
                tf.pan_x + tile.x as f32 * sx,
                tf.pan_y + tile.y as f32 * sy,
                tile.width as f32 * sx,
                tile.height as f32 * sy,
            );
            // Keep each visible surface in its own retained view slot when panning.
            views.push(if rect.intersect(viewport).is_some() {
                surfaces.show(page, index, image, rect)
            } else {
                surfaces.hide(index)
            });
        }
        views
    })
}

fn active_crop_rect(tool: &ToolFsm, out_w: u32, out_h: u32) -> Option<Rect2> {
    if let ActiveInteraction::Creating {
        tool: ToolMode::Crop,
        start_img,
        current_img,
        shift,
    } = tool.interaction
    {
        return Some(crate::features::edit_canvas::crop_drag_rect(
            start_img,
            current_img,
            shift,
            tool.settings.crop_aspect,
            out_w,
            out_h,
        ));
    }
    tool.staged_crop
        .map(|r| Rect2::new(r.x as f32, r.y as f32, r.width as f32, r.height as f32))
}

fn crop_overlay(vp: Rect2, size: Size2) -> Vec<AnyView> {
    let x0 = vp.x.clamp(0.0, size.width);
    let x1 = vp.right().clamp(x0, size.width);
    let y0 = vp.y.clamp(0.0, size.height);
    let y1 = vp.bottom().clamp(y0, size.height);
    let mut views = Vec::with_capacity(5);
    for band in [
        Rect2::new(0.0, 0.0, size.width, y0),
        Rect2::new(0.0, y1, size.width, size.height - y1),
        Rect2::new(0.0, y0, x0, y1 - y0),
        Rect2::new(x1, y0, size.width - x1, y1 - y0),
    ] {
        views.push(outline(band, "images-scrim"));
    }
    views.push(outline(vp, "images-outline"));
    views
}

fn push_selection_overlays(
    views: &mut Vec<AnyView>,
    tool: &ToolFsm,
    items: &[AnnotationItem],
    tf: ViewportTransform,
) {
    if tool.selection.len() == 1
        && let Some(id) = tool.selection.primary()
        && let Some(item) = items.iter().find(|item| item.id == id)
    {
        // Isolate line/arrow vs rectangular selection boxes via `Either` so `AnyView::rebuild`
        // never leaks `style:transform` or `style:height` across differing selection shapes.
        views.push(AnyView::new(match &item.kind {
            AnnotationKind::Line { start, end, .. } | AnnotationKind::Arrow { start, end, .. } => {
                let a = tf.image_to_viewport(*start);
                let b = tf.image_to_viewport(*end);
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                Either::Left(view! {
                    box(
                        class = "images-line-selection",
                        style:left = px(a.x),
                        style:top = px(a.y),
                        style:width = px(dx.hypot(dy)),
                        style:transform = format!("rotate({}rad)", dy.atan2(dx)),
                    )
                })
            }
            _ => Either::Right(
                outline_box(
                    tf.image_rect_to_viewport(item.visual_bounds()),
                    "images-outline",
                )
                .into_view(),
            ),
        }));
        if tool.tool == ToolMode::Pointer {
            let half = HANDLE_SIZE_PX * 0.5;
            for (_, point) in handles_for_item(item) {
                let at = tf.image_to_viewport(point);
                views.push(outline(
                    Rect2::new(at.x - half, at.y - half, HANDLE_SIZE_PX, HANDLE_SIZE_PX),
                    "images-handle",
                ));
            }
        }
    } else if let Some(rect) = tool.selection.union_bounds(items) {
        for item in items.iter().filter(|i| tool.selection.contains(i.id)) {
            views.push(outline(
                tf.image_rect_to_viewport(item.visual_bounds()),
                "images-outline images-member",
            ));
        }
        views.push(outline(
            tf.image_rect_to_viewport(rect),
            "images-outline images-dashed",
        ));
    }
}

fn overlays(page: Page, hover: Memo<HoverTarget>) -> Vec<AnyView> {
    let w = page.window();
    w.paint.track();
    w.overlay.track();
    // Read `hover` before borrowing `State` so Memo recomputation never re-borrows `p.read`.
    let hover_target = hover.get();
    let size = w.size.get();
    page.read(|s| {
        let Some(doc) = &s.doc else {
            return Vec::new();
        };
        let tf = s.transform;
        let (out_w, out_h) = doc.output_dimensions();
        if let Some(crop_rect) = active_crop_rect(&s.tool, out_w, out_h) {
            return crop_overlay(tf.image_rect_to_viewport(crop_rect), size);
        }

        let mut canvas_views = Vec::new();
        let mut marquee_view = None;
        match s.tool.interaction {
            ActiveInteraction::Marquee {
                start_img,
                current_img,
                ..
            } => {
                let vp = tf.image_rect_to_viewport(ViewportTransform::normalize_drag_rect(
                    start_img,
                    current_img,
                ));
                marquee_view = Some(outline(vp, "images-outline images-marquee"));
            }
            ActiveInteraction::Creating {
                tool: ToolMode::Blur | ToolMode::Mosaic,
                start_img,
                current_img,
                ..
            } => {
                let vp = tf.image_rect_to_viewport(ViewportTransform::normalize_drag_rect(
                    start_img,
                    current_img,
                ));
                canvas_views.push(outline(vp, "images-outline"));
            }
            _ => {}
        }

        let items = s.preview_objects.as_deref().unwrap_or(&doc.annotations);
        if matches!(s.tool.interaction, ActiveInteraction::Idle)
            && let HoverTarget::Body {
                id,
                discover_redaction: true,
            } = hover_target
            && let Some(item) = items.iter().find(|item| item.id == id)
        {
            canvas_views.push(outline(
                tf.image_rect_to_viewport(item.visual_bounds()),
                "images-outline images-dashed",
            ));
        }

        push_selection_overlays(&mut canvas_views, &s.tool, items, tf);

        let mut views = Vec::new();
        let viewport = Rect2::new(0.0, 0.0, size.width, size.height);
        if !canvas_views.is_empty()
            && let Some(clip) = tf
                .image_rect_to_viewport(doc.canvas_bounds())
                .expand(OVERLAY_HANDLE_MARGIN_PX)
                .intersect(viewport)
        {
            views.push(AnyView::new(view! {
                box(
                    class = "images-overlay-clip",
                    style:left = px(clip.x),
                    style:top = px(clip.y),
                    style:width = px(clip.width),
                    style:height = px(clip.height),
                ) {
                    box(
                        class = "images-overlay-origin",
                        style:left = px(-clip.x),
                        style:top = px(-clip.y),
                        style:width = px(size.width),
                        style:height = px(size.height),
                    ) {
                        {canvas_views}
                    }
                }
            }));
        }
        if let Some(marquee) = marquee_view {
            views.push(marquee);
        }
        views
    })
}

#[component]
pub(super) fn CanvasView(page: Page) -> impl IntoView {
    let node = page.window().viewport;
    let has_doc = Memo::new(move |_| {
        page.window().version.track();
        page.read(|s| s.doc.is_some())
    });
    let label = move || {
        page.window().version.track();
        page.read(|s| {
            s.doc
                .as_ref()
                .map(|d| d.decoded.origin.display_name())
                .unwrap_or_else(|| gds::i18n::text("empty-title"))
        })
    };
    let surfaces = RefCell::new(tile::Tiles::default());
    let pointer = page.window().pointer;
    let is_eyedropper = Memo::new(move |_| {
        page.window().version.track();
        page.read(|s| s.doc.is_some() && s.tool.tool == ToolMode::Eyedropper)
    });
    let hover = Memo::new(move |_| {
        let Some(pt) = pointer.get() else {
            return HoverTarget::None;
        };
        let w = page.window();
        w.version.track();
        w.overlay.track();
        w.paint.track();
        page.read(|s| {
            s.doc.as_ref().map_or(HoverTarget::None, |doc| {
                let point = s.transform.viewport_to_image(pt);
                if !doc.canvas_bounds().contains(point) {
                    return HoverTarget::None;
                }
                hover_test_canvas(
                    s.preview_objects.as_deref().unwrap_or(&doc.annotations),
                    &s.tool.selection,
                    point,
                    s.tool.tool,
                    s.transform.scale,
                )
            })
        })
    });
    let previous_click = Cell::new(None::<(std::time::Instant, Point2)>);
    let active_button_down = Rc::new(Cell::new(None::<PointerButton>));
    let active_button_up = Rc::clone(&active_button_down);
    let active_button_cancel = Rc::clone(&active_button_down);

    view! {
        box(
            node_ref = node,
            class = "images-viewport",
            style:cursor = move || {
                page.window().version.track();
                let target = hover.get();
                Some(cursor_at(page, target).to_owned())
            },
            tabindex = Focus::Sequential,
            a11y:role = move || if has_doc.get() { Role::Image } else { Role::Region },
            a11y:label = label,
            on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                page.dismiss_popovers();
                if active_button_down.get().is_some() {
                    if page.read(|s| s.pan.is_some() || s.tool.is_pointer_gesture()) {
                        return;
                    }
                    active_button_down.set(None);
                }
                if ev.button != Some(PointerButton::Primary) {
                    previous_click.set(None);
                }
                let Some(button) = ev.button.filter(|button| {
                    matches!(button, PointerButton::Primary | PointerButton::Middle)
                }) else {
                    return;
                };
                if !ev.primary
                    || page.read(|s| s.doc.is_none())
                    || page.window().busy.get_untracked()
                    || page.is_loading_untracked()
                {
                    return;
                }
                let pt = page.point(ev.position);
                let double = if button == PointerButton::Primary {
                    let now = std::time::Instant::now();
                    let matched = previous_click.get().is_some_and(|(time, at)| {
                        now.duration_since(time).as_millis() < DOUBLE_CLICK_MAX_MS
                            && (at.x - pt.x).hypot(at.y - pt.y) < DOUBLE_CLICK_MAX_DISTANCE_PX
                    });
                    if matched {
                        previous_click.set(None);
                    } else {
                        previous_click.set(Some((now, pt)));
                    }
                    matched
                } else {
                    false
                };
                active_button_down.set(Some(button));
                page.down(pt, ev.modifiers, Some(button), double);
                ev.capture_pointer();
                ev.prevent_default();
            },
            on:pointer_move = move |ev: &mut EventCx<'_, events::PointerMove>| {
                let pt = page.point(ev.position);
                pointer.set(Some(pt));
                page.moved(pt, ev.modifiers);
            },
            on:pointer_leave = move |_| pointer.set(None),
            on:pointer_up = move |ev: &mut EventCx<'_, events::PointerUp>| {
                let Some(pressed) = active_button_up.get() else {
                    return;
                };
                if !ev.primary || ev.button != Some(pressed) {
                    return;
                }
                active_button_up.set(None);
                page.up(page.point(ev.position), ev.modifiers);
                ev.release_pointer();
            },
            on:pointer_cancel = move |ev: &mut EventCx<'_, events::PointerCancel>| {
                if active_button_cancel.take().is_some() {
                    ev.release_pointer();
                }
                page.cancel_gesture();
            },
            on:wheel = move |ev: &mut EventCx<'_, events::Wheel>| {
                let delta = ev.delta.to_pixels(CssPx(WHEEL_LINE_PX));
                if delta.height.0.abs() < f32::EPSILON || page.read(|s| s.doc.is_none()) {
                    return;
                }
                let pt = page.point(ev.position);
                page.change(|s| {
                    s.transform
                        .zoom_around_cursor((-delta.height.0 * WHEEL_ZOOM_SENSITIVITY).exp(), pt);
                });
                page.zoom_changed();
                ev.prevent_default();
            },
        ) {
            {checkerboard(page)}
            {move || image_tiles(page, &surfaces)}
            {move || overlays(page, hover)}
            {move || eyedropper_loupe(page, is_eyedropper, pointer)}
            {move || (!has_doc.get()).then(|| view! { EmptyState(page = page) }.into_view())}
            {move || {
                (page.is_loading() && has_doc.get()).then(|| {
                    view! {
                        row(class = "images-loading-pill", a11y:role = Role::Status) {
                            Spinner(size = 14.0)
                            text { {move || gds::i18n::text("loading-image")} }
                        }
                    }
                })
            }}
        }
    }
}

fn eyedropper_loupe(
    page: Page,
    is_eyedropper: Memo<bool>,
    pointer: RwSignal<Option<Point2>, LocalStorage>,
) -> Option<AnyView> {
    if !is_eyedropper.get() {
        return None;
    }
    let w = page.window();
    w.version.track();
    w.paint.track();
    let vp_pt = pointer.get()?;
    let size = w.size.get();
    let (px_x, px_y, color) =
        page.read(|s| sample_canvas_rgba(s, s.transform.viewport_to_image(vp_pt)))?;
    let hex = format_hex_rgb(color);
    let label = if color.a < 255 {
        let pct = (u32::from(color.a) * 100 + 127) / 255;
        format!("{hex} {pct}% · {px_x},{px_y}")
    } else {
        format!("{hex} · {px_x},{px_y}")
    };
    let swatch_color = if color.a < 255 {
        format!(
            "rgba({}, {}, {}, {:.3})",
            color.r,
            color.g,
            color.b,
            f32::from(color.a) / 255.0
        )
    } else {
        hex
    };
    let approx_w = (label.chars().count() as f32 * 7.2 + 34.0).max(120.0);
    let approx_h = 28.0;
    let left = if vp_pt.x + 16.0 + approx_w <= size.width - 8.0 {
        vp_pt.x + 16.0
    } else {
        (vp_pt.x - approx_w - 12.0).max(8.0)
    };
    let top = if vp_pt.y + 16.0 + approx_h <= size.height - 8.0 {
        vp_pt.y + 16.0
    } else {
        (vp_pt.y - approx_h - 12.0).max(8.0)
    };
    Some(AnyView::new(view! {
        row(
            class = "images-eyedropper-pill",
            style:left = px(left),
            style:top = px(top),
        ) {
            box(
                class = "images-eyedropper-swatch",
                style:background-color = swatch_color,
            )
            text(class = "images-eyedropper-text") { {label} }
        }
    }))
}

pub(super) fn external_file_banner(page: Page) -> Option<AnyView> {
    use gds::ui::{
        IconButtonProps, IconName, IconProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
    };

    let notice = page.window().external_notice.get();
    match notice {
        ExternalFileNotice::None => None,
        ExternalFileNotice::Modified { .. } => Some(AnyView::new(view! {
            row(class = "images-empty-banner-slot") {
                row(
                    class = "images-banner",
                    a11y:role = Role::Status,
                    a11y:label = move || gds::i18n::text("external-banner-modified"),
                ) {
                    Icon(name = IconName::RefreshCw, size = 16.0) {}
                    text(class = "images-banner-text") {
                        {move || gds::i18n::text("external-banner-modified")}
                    }
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Outline,
                        on:click = move |_| {
                            if let Some(path) = page.path() {
                                page.open_path(path);
                            }
                        },
                    ) {
                        {move || gds::i18n::text("external-banner-reload")}
                    }
                    IconButton(
                        icon = IconName::X,
                        size = ButtonSize::IconSm,
                        label = Signal::derive_local(|| gds::i18n::text("close")),
                        on:click = move |_| page.dismiss_external_notice(),
                    )
                }
            }
        })),
        ExternalFileNotice::Deleted => Some(AnyView::new(view! {
            row(class = "images-empty-banner-slot") {
                row(
                    class = "images-banner",
                    a11y:role = Role::Status,
                    a11y:label = move || gds::i18n::text("external-banner-deleted"),
                ) {
                    Icon(name = IconName::Info, size = 16.0) {}
                    text(class = "images-banner-text") {
                        {move || gds::i18n::text("external-banner-deleted")}
                    }
                    IconButton(
                        icon = IconName::X,
                        size = ButtonSize::IconSm,
                        label = Signal::derive_local(|| gds::i18n::text("close")),
                        on:click = move |_| page.dismiss_external_notice(),
                    )
                }
            }
        })),
    }
}

fn clipboard_banner(page: Page) -> Option<AnyView> {
    use crate::shared::clipboard::ClipboardOfferKind;
    use gds::ui::{
        IconButtonProps, IconName, IconProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
    };

    page.window().version.track();
    let offer = match &*page.window().clipboard.borrow() {
        ClipboardBannerState::Offered(offer) => offer.clone(),
        ClipboardBannerState::Idle
        | ClipboardBannerState::Probing
        | ClipboardBannerState::Dismissed => return None,
    };
    let message = match offer {
        ClipboardOfferKind::LocalImageFile(path) => {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            format!("{} {name}", gds::i18n::text("clipboard-banner-file"))
        }
        ClipboardOfferKind::RawImageMime(_) => gds::i18n::text("clipboard-banner-image"),
    };
    Some(AnyView::new(view! {
        row(class = "images-empty-banner-slot") {
            row(
                class = "images-banner",
                a11y:role = Role::Status,
                a11y:label = message.clone(),
            ) {
                Icon(name = IconName::Clipboard, size = 16.0) {}
                text(class = "images-banner-text") { {message} }
                Button(
                    size = ButtonSize::Sm,
                    variant = ButtonVariant::Outline,
                    on:click = move |_| {
                        page.window().clipboard.replace(ClipboardBannerState::Idle);
                        page.changed();
                        page.open_clipboard();
                    },
                ) {
                    {move || gds::i18n::text("clipboard-banner-open")}
                }
                IconButton(
                    icon = IconName::X,
                    size = ButtonSize::IconSm,
                    label = Signal::derive_local(|| gds::i18n::text("close")),
                    on:click = move |_| {
                        page.window()
                            .clipboard
                            .replace(ClipboardBannerState::Dismissed);
                        page.changed();
                    },
                )
            }
        }
    }))
}

#[component]
fn EmptyState(page: Page) -> impl IntoView {
    use super::commands::Command;
    use gds::ui::{
        IconName, IconProps,
        button::{ButtonProps, ButtonVariant},
    };

    move || {
        if page.is_loading() {
            Either::Left(view! {
                column(class = "images-empty") {
                    Spinner(size = 28.0)
                    text { {move || gds::i18n::text("loading-image")} }
                }
            })
        } else {
            Either::Right(view! {
                column(class = "images-empty") {
                    {move || clipboard_banner(page)}
                    box(class = "images-empty-icon") {
                        Icon(name = IconName::Image, size = 48.0) {}
                    }
                    text(class = "images-empty-title") { {move || gds::i18n::text("empty-title")} }
                    text(class = "images-empty-help") { {move || gds::i18n::text("empty-subtitle")} }
                    row(class = "images-empty-actions") {
                        Button(
                            icon = Command::Open.icon(),
                            shortcut = Command::Open.shortcut(),
                            on:click = move |_| page.action(Command::Open),
                        ) {
                            {move || Command::Open.label()}
                        }
                        Button(
                            variant = ButtonVariant::Outline,
                            icon = Command::OpenFolder.icon(),
                            shortcut = Command::OpenFolder.shortcut(),
                            on:click = move |_| page.action(Command::OpenFolder),
                        ) {
                            {move || Command::OpenFolder.label()}
                        }
                        Button(
                            variant = ButtonVariant::Outline,
                            icon = Command::Paste.icon(),
                            shortcut = Command::Paste.shortcut(),
                            on:click = move |_| page.action(Command::Paste),
                        ) {
                            {move || Command::Paste.label()}
                        }
                    }
                }
            })
        }
    }
}
