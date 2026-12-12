//! In-process mail reader. Only prepared, inert mail HTML reaches Blitz.
mod layout;

#[cfg(test)]
mod tests;

use super::{
    CanvasTheme, IMAGE_BASE, Input, LINK_BASE, PaintSlice, Pointer, RenderedFrame, Update,
    presentation::{Prepared, ThemeSupport},
    remote_images,
};
use crate::shared::network::Route;
use anyhow::{Context, Result};
use anyrender::{ImageRenderer, PaintScene};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use blitz_dom::{Document, DocumentConfig, NodeData, util::ToColorColor as _};
use blitz_html::{HtmlDocument, HtmlProvider};
use blitz_traits::{
    events::{
        BlitzPointerEvent, BlitzPointerId, MouseEventButton, MouseEventButtons, PointerCoords,
        UiEvent,
    },
    navigation::{NavigationOptions, NavigationProvider},
    net::{NetHandler, NetProvider, Request},
    shell::{ColorScheme, ShellProvider, Viewport},
};
use gds::service::task_manager::Scope;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::mpsc;
use zgui::scene::peniko::{Color, Fill, kurbo::Rect};

pub(super) enum Event {
    Input(Input),
    ResourceReady,
    Shutdown,
}

/// Maximum rasterized tile dimension in physical pixels, keeping every uploaded texture well
/// within WebGPU / wgpu limits even for very long emails on HiDPI displays.
pub(crate) const MAX_TILE_DIM: u32 = 4096;

#[derive(Clone, Copy)]
pub(super) struct ViewportInit {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub zoom: u16,
    pub theme: CanvasTheme,
    pub slice: Option<PaintSlice>,
}

pub(super) struct RemoteContext {
    pub scope: Scope,
    pub route: Route,
    pub cancelled: Arc<AtomicBool>,
}

struct WakeupShell {
    wake_tx: mpsc::UnboundedSender<Event>,
    suppress_redraw: Arc<AtomicBool>,
}
impl ShellProvider for WakeupShell {
    fn request_redraw(&self) {
        if !self.suppress_redraw.load(Ordering::Relaxed) {
            let _ = self.wake_tx.send(Event::ResourceReady);
        }
    }
}

struct MessageLinks {
    targets: Vec<String>,
    updates: mpsc::Sender<Update>,
}
impl NavigationProvider for MessageLinks {
    fn navigate_to(&self, options: NavigationOptions) {
        if let Some(idx) = options
            .url
            .as_str()
            .strip_prefix(LINK_BASE)
            .and_then(|s| s.parse::<usize>().ok())
            && let Some(url) = self.targets.get(idx)
        {
            let _ = self.updates.blocking_send(Update::Link(url.clone()));
        }
    }
}

// The MIME preparer has already validated embedded images and indexed approved remote image URLs.
// External resources are never contacted unless explicitly enabled via `RemoteContext`.
struct MailImages {
    urls: Arc<[String]>,
    pending: Arc<Mutex<remote_images::PendingHandlers>>,
    allow_remote: bool,
}
impl NetProvider for MailImages {
    fn fetch(&self, _: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.as_str();
        if let Some((kind, data)) = url.split_once(',')
            && kind.starts_with("data:image/")
            && kind.ends_with(";base64")
            && let Ok(bytes) = STANDARD.decode(data)
        {
            handler.bytes(url.to_owned(), bytes.into());
            return;
        }
        if self.allow_remote
            && let Some(idx) = url
                .strip_prefix(IMAGE_BASE)
                .and_then(|s| s.parse::<usize>().ok())
            && let Some(target) = self.urls.get(idx)
        {
            if let Some(cached) = remote_images::cached_fresh(target) {
                handler.bytes(url.to_owned(), cached);
            } else if let Ok(mut pending) = self.pending.lock() {
                pending
                    .entry(idx)
                    .or_default()
                    .push((url.to_owned(), handler));
            }
        }
    }
}

fn viewport(width: u32, height: u32, scale: f32, zoom: u16, dark: bool) -> Viewport {
    let scheme = if dark {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    };
    let mut viewport = Viewport::new(width, height, scale, scheme);
    viewport.zoom = f32::from(zoom) / 100.;
    viewport
}

struct ThemeSheet {
    active_css: Option<String>,
}

impl ThemeSheet {
    fn new() -> Self {
        Self { active_css: None }
    }

    fn apply(&mut self, document: &mut HtmlDocument, theme: CanvasTheme) {
        let scheme = if theme.dark { "dark" } else { "light" };
        let [fr, fg, fb] = theme.foreground;
        let [lr, lg, lb] = theme.link;
        let next = format!(
            ":root {{ color-scheme: {scheme}; color: #{fr:02x}{fg:02x}{fb:02x}; }}\n\
             a {{ color: #{lr:02x}{lg:02x}{lb:02x}; }}"
        );
        if self.active_css.as_deref() == Some(next.as_str()) {
            return;
        }
        if let Some(prev) = self.active_css.take() {
            document.remove_user_agent_stylesheet(&prev);
        }
        document.add_user_agent_stylesheet(&next);
        self.active_css = Some(next);
    }
}

fn srgb_brightness(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Detect legacy HTML emails that rely on an implicit white browser background or implicit dark
/// default text, which would become unreadable on a dark canvas with light UA ink.
fn has_dark_canvas_contrast_conflict(document: &HtmlDocument, theme: CanvasTheme) -> bool {
    let canvas_lum = srgb_brightness(
        f32::from(theme.background[0]) / 255.0,
        f32::from(theme.background[1]) / 255.0,
        f32::from(theme.background[2]) / 255.0,
    );
    let root_id = document.root_element().id;
    let mut stack = vec![(root_id, canvas_lum)];
    while let Some((node_id, inherited_bg)) = stack.pop() {
        let Some(node) = document.get_node(node_id) else {
            continue;
        };
        let Some(el) = node.element_data() else {
            continue;
        };
        if matches!(
            el.name.local,
            blitz_dom::local_name!("head")
                | blitz_dom::local_name!("style")
                | blitz_dom::local_name!("title")
        ) {
            continue;
        }
        let mut local_bg = inherited_bg;
        if let Some(style) = node.primary_styles() {
            if style.clone_display().is_none() {
                continue;
            }
            let current = style.clone_color();
            let bg = style
                .clone_background_color()
                .resolve_to_absolute(&current)
                .as_color_color();
            if bg.components[3] >= 0.5 {
                local_bg = srgb_brightness(bg.components[0], bg.components[1], bg.components[2]);
            }
            let has_visible_text = node.children.iter().any(|child_id| {
                document.get_node(*child_id).is_some_and(|child| {
                    matches!(&child.data, NodeData::Text(text) if !text.content.trim().is_empty())
                })
            });
            if has_visible_text {
                let fg = current.as_color_color();
                if fg.components[3] >= 0.3 {
                    let fg_lum =
                        srgb_brightness(fg.components[0], fg.components[1], fg.components[2]);
                    if (local_bg > 0.65 && fg_lum > 0.65) || (local_bg < 0.30 && fg_lum < 0.45) {
                        return true;
                    }
                }
            }
        }
        for &child_id in node.children.iter().rev() {
            stack.push((child_id, local_bg));
        }
    }
    false
}

fn pointer_coords(
    document: &HtmlDocument,
    x: f32,
    y: f32,
    document_space: bool,
) -> ((f32, f32), (f32, f32)) {
    let scale = document.viewport().scale();
    let scroll = document.viewport_scroll();
    if document_space {
        let page_x = x / scale;
        let page_y = y / scale;
        (
            (page_x - scroll.x as f32, page_y - scroll.y as f32),
            (page_x, page_y),
        )
    } else {
        let client_x = x / scale;
        let client_y = y / scale;
        (
            (client_x, client_y),
            (client_x + scroll.x as f32, client_y + scroll.y as f32),
        )
    }
}

/// Measure the farthest visible right edge across unclipped layout descendants so overflowing
/// table cells (`<table width="600"><td style="width:600px;padding:20px">`) are never clipped
/// when Blitz's root `content_size.width` stops at the table border box.
fn visible_horizontal_extent(document: &HtmlDocument) -> f32 {
    let root = document.root_element();
    let mut max_right = root
        .final_layout
        .size
        .width
        .max(root.final_layout.content_size.width);
    let mut stack = vec![(root.id, 0.0_f32)];
    while let Some((node_id, origin_x)) = stack.pop() {
        let Some(node) = document.get_node(node_id) else {
            continue;
        };
        let mut clips_x = false;
        if let Some(style) = node.primary_styles() {
            if style.clone_display().is_none() {
                continue;
            }
            let ox = style.clone_overflow_x();
            clips_x = ox.is_scrollable() || format!("{ox:?}") == "Clip";
        }
        let layout = node.final_layout;
        let box_x = origin_x + layout.location.x;
        let right = if clips_x {
            box_x + layout.size.width
        } else {
            box_x + layout.size.width.max(layout.content_size.width)
        };
        if right > max_right {
            max_right = right;
        }
        if !clips_x && let Some(children) = node.layout_children.borrow().as_ref() {
            for &child_id in children {
                stack.push((child_id, box_x));
            }
        }
    }
    max_right
}

/// Measure the full document's content size in host CSS pixels (with `zoom` applied), plus
/// an explicit horizontal overflow width only when content genuinely exceeded the layout viewport.
///
/// HTML emails frequently declare `html, body { height: 100% }`, which stretches the root box to
/// the host scrollport height even when the actual message ends much higher. When the root height
/// matches the layout viewport without overflowing it, derive the vertical extent from `<body>`'s
/// actual laid-out children / inline content instead.
fn content_metrics(document: &HtmlDocument) -> (f32, f32, Option<f32>) {
    let zoom = document.viewport().zoom.max(0.01);
    let hidpi_scale = document.viewport().hidpi_scale.max(1.0);
    let vp_w_css = document.viewport().window_size.0 as f32 / hidpi_scale;
    let root = document.root_element();
    let root_layout = root.final_layout;
    let doc_width = visible_horizontal_extent(document);
    let mut doc_height = root_layout.size.height.max(root_layout.content_size.height);

    let vp_h = document.viewport().window_size.1 as f32 / document.viewport().scale().max(0.01);
    if (root_layout.size.height - vp_h).abs() <= 1.0
        && root_layout.content_size.height <= vp_h + 1.0
        && let Some(body) = root.children.iter().find_map(|id| {
            document.get_node(*id).filter(|node| {
                node.element_data()
                    .is_some_and(|el| el.name.local == blitz_dom::local_name!("body"))
            })
        })
    {
        let body_layout = body.final_layout;
        let body_top = root_layout.padding.top + root_layout.border.top + body_layout.location.y;
        let body_bottom_chrome = body_layout.padding.bottom
            + body_layout.border.bottom
            + body_layout.margin.bottom
            + root_layout.padding.bottom
            + root_layout.border.bottom;
        let mut inner_bottom = 0.0_f32;
        let mut has_children = false;
        if let Some(children) = body.layout_children.borrow().as_ref() {
            for &child_id in children {
                if let Some(child) = document.get_node(child_id) {
                    let cl = child.final_layout;
                    let height = cl.size.height.max(cl.content_size.height);
                    if height > 0.0 || cl.size.width > 0.0 {
                        has_children = true;
                        inner_bottom = inner_bottom.max(cl.location.y + height + cl.margin.bottom);
                    }
                }
            }
        }
        let measured = if has_children {
            Some(body_top + inner_bottom + body_bottom_chrome)
        } else if body_layout.content_size.height > 0.0 {
            Some(body_top + body_layout.content_size.height + body_bottom_chrome)
        } else {
            None
        };
        if let Some(height) = measured
            && height > 0.0
            && height < doc_height
        {
            doc_height = height;
        }
    }

    let scaled_width = doc_width * zoom;
    let content_width = scaled_width.ceil().max(1.0);
    let overflow_width = (scaled_width > vp_w_css + 1.0).then_some(content_width);
    (
        content_width,
        (doc_height * zoom).ceil().max(1.0),
        overflow_width,
    )
}

fn has_anchor_state(document: &HtmlDocument, node_id: usize) -> (bool, bool) {
    let mut has_anchor = false;
    let mut has_href = false;
    let mut current = Some(node_id);
    while let Some(id) = current {
        let Some(node) = document.get_node(id) else {
            break;
        };
        if let Some(el) = node.element_data()
            && el.name.local == blitz_dom::local_name!("a")
        {
            has_anchor = true;
            if el.attr(blitz_dom::local_name!("href")).is_some() {
                has_href = true;
                break;
            }
        }
        current = node.layout_parent.get();
    }
    (has_anchor, has_href)
}

fn cursor_for_hover(document: &HtmlDocument, is_text: bool) -> &'static str {
    let name = document.get_cursor().map_or("default", |icon| icon.name());
    if name == "pointer"
        && let Some(node_id) = document.get_hover_node_id()
    {
        let (has_anchor, has_href) = has_anchor_state(document, node_id);
        // Blitz treats every `<a>` element as a link even when `href` was absent or stripped.
        if has_anchor && !has_href {
            return if is_text { "text" } else { "default" };
        }
    }
    match name {
        "dnd-ask" | "all-resize" => "default",
        other => other,
    }
}

struct CursorTracker {
    last_pointer: Option<(f32, f32)>,
    last_is_text: bool,
    last_cursor: &'static str,
}

impl Default for CursorTracker {
    fn default() -> Self {
        Self {
            last_pointer: None,
            last_is_text: false,
            last_cursor: "default",
        }
    }
}

impl CursorTracker {
    fn update_hover(
        &mut self,
        document: &mut HtmlDocument,
        suppress_redraw: &AtomicBool,
        x: f32,
        y: f32,
        document_space: bool,
        updates: &mpsc::Sender<Update>,
    ) {
        self.last_pointer = Some((x, y));
        let (_, (page_x, page_y)) = pointer_coords(document, x, y, document_space);
        let hit = document.hit(page_x, page_y);
        let is_text = hit.is_some_and(|h| h.is_text);
        let same_node_diff_text =
            hit.map(|h| h.node_id) == document.get_hover_node_id() && is_text != self.last_is_text;

        suppress_redraw.store(true, Ordering::Relaxed);
        // `BaseDocument::set_hover_to` returns early when `node_id` is unchanged even if moving
        // between a block's blank box (`is_text = false`) and its inline text (`is_text = true`).
        if same_node_diff_text {
            document.clear_hover();
        }
        document.set_hover_to(page_x, page_y);
        suppress_redraw.store(false, Ordering::Relaxed);

        self.last_is_text = is_text;
        self.emit(document, updates);
    }

    fn sync_after_pointer(
        &mut self,
        document: &HtmlDocument,
        x: f32,
        y: f32,
        document_space: bool,
        updates: &mpsc::Sender<Update>,
    ) {
        if x >= 0.0 && y >= 0.0 {
            self.last_pointer = Some((x, y));
            let (_, (page_x, page_y)) = pointer_coords(document, x, y, document_space);
            self.last_is_text = document.hit(page_x, page_y).is_some_and(|h| h.is_text);
        }
        self.emit(document, updates);
    }

    fn clear(
        &mut self,
        document: &mut HtmlDocument,
        suppress_redraw: &AtomicBool,
        updates: &mpsc::Sender<Update>,
    ) {
        self.last_pointer = None;
        self.last_is_text = false;
        suppress_redraw.store(true, Ordering::Relaxed);
        document.clear_hover();
        suppress_redraw.store(false, Ordering::Relaxed);
        self.emit_value("default", updates);
    }

    fn refresh(
        &mut self,
        document: &mut HtmlDocument,
        suppress_redraw: &AtomicBool,
        document_space: bool,
        updates: &mpsc::Sender<Update>,
    ) {
        if let Some((x, y)) = self.last_pointer {
            self.update_hover(document, suppress_redraw, x, y, document_space, updates);
        }
    }

    fn emit(&mut self, document: &HtmlDocument, updates: &mpsc::Sender<Update>) {
        let next = cursor_for_hover(document, self.last_is_text);
        self.emit_value(next, updates);
    }

    fn emit_value(&mut self, next: &'static str, updates: &mpsc::Sender<Update>) {
        if next != self.last_cursor {
            self.last_cursor = next;
            let _ = updates.blocking_send(Update::Cursor(next));
        }
    }
}

fn send_pointer(
    document: &mut HtmlDocument,
    action: Pointer,
    x: f32,
    y: f32,
    document_space: bool,
    pressed: &mut bool,
) {
    match action {
        Pointer::Down => *pressed = true,
        Pointer::Up => *pressed = false,
        Pointer::Move => {}
    }
    let ((client_x, client_y), (page_x, page_y)) = pointer_coords(document, x, y, document_space);
    let pointer = BlitzPointerEvent {
        id: BlitzPointerId::Mouse,
        is_primary: true,
        coords: PointerCoords {
            screen_x: client_x,
            screen_y: client_y,
            client_x,
            client_y,
            page_x,
            page_y,
        },
        button: MouseEventButton::Main,
        buttons: if *pressed {
            MouseEventButtons::Primary
        } else {
            MouseEventButtons::None
        },
        mods: Default::default(),
        details: Default::default(),
        element: Default::default(),
        active_pointers: Default::default(),
    };
    document.handle_ui_event(match action {
        Pointer::Move => UiEvent::PointerMove(pointer),
        Pointer::Down => UiEvent::PointerDown(pointer),
        Pointer::Up => UiEvent::PointerUp(pointer),
    });
}

#[cfg(test)]
pub(super) fn read(
    prepared: Prepared,
    width: u32,
    height: u32,
    scale: f32,
    zoom: u16,
    mut inputs: mpsc::UnboundedReceiver<Input>,
    updates: mpsc::Sender<Update>,
) -> Result<()> {
    let (tx, rx) = mpsc::unbounded_channel();
    while let Ok(input) = inputs.try_recv() {
        let _ = tx.send(Event::Input(input));
    }
    let _ = tx.send(Event::Shutdown);
    read_session(
        prepared,
        ViewportInit {
            width,
            height,
            scale,
            zoom,
            theme: CanvasTheme::LIGHT_PAPER,
            slice: None,
        },
        None,
        rx,
        tx,
        updates,
    )
}

fn resolve_theme(requested: CanvasTheme, support: ThemeSupport) -> (CanvasTheme, bool) {
    if !requested.dark {
        return (requested, false);
    }
    match support {
        ThemeSupport::PlainOrUnstyled | ThemeSupport::ExplicitDarkCss => (requested, false),
        ThemeSupport::DeclaredColorScheme => (requested, true),
        ThemeSupport::LightOnly => (CanvasTheme::LIGHT_PAPER, false),
    }
}

pub(super) fn read_session(
    prepared: Prepared,
    init: ViewportInit,
    remote: Option<RemoteContext>,
    mut events: mpsc::UnboundedReceiver<Event>,
    wake_tx: mpsc::UnboundedSender<Event>,
    updates: mpsc::Sender<Update>,
) -> Result<()> {
    let ViewportInit {
        width,
        height,
        scale,
        zoom,
        theme,
        slice,
    } = init;
    let theme_support = prepared.theme_support;
    let (mut effective_theme, mut probe_dark_contrast) = resolve_theme(theme, theme_support);
    let urls: Arc<[String]> = Arc::from(prepared.remote_images);
    let pending: Arc<Mutex<remote_images::PendingHandlers>> =
        Arc::new(Mutex::new(Default::default()));
    let allow_remote = remote.is_some() && !urls.is_empty();
    let suppress_redraw = Arc::new(AtomicBool::new(false));
    let config = DocumentConfig {
        viewport: Some(viewport(width, height, scale, zoom, effective_theme.dark)),
        html_parser_provider: Some(Arc::new(HtmlProvider)),
        navigation_provider: Some(Arc::new(MessageLinks {
            targets: prepared.links,
            updates: updates.clone(),
        })),
        net_provider: Some(Arc::new(MailImages {
            urls: Arc::clone(&urls),
            pending: Arc::clone(&pending),
            allow_remote,
        })),
        shell_provider: Some(Arc::new(WakeupShell {
            wake_tx,
            suppress_redraw: Arc::clone(&suppress_redraw),
        })),
        ..Default::default()
    };
    let mut document = HtmlDocument::from_html(&prepared.html, config);
    let mut theme_sheet = ThemeSheet::new();
    theme_sheet.apply(&mut document, effective_theme);
    let mut layout = layout::MailLayout::new(&mut document);
    let mut renderer =
        VelloCpuImageRenderer::new(width.clamp(1, MAX_TILE_DIM), height.clamp(1, MAX_TILE_DIM));
    let mut rendered_size = (width.clamp(1, MAX_TILE_DIM), height.clamp(1, MAX_TILE_DIM));
    let mut current_viewport = (width, height, scale.to_bits(), zoom, theme);
    let mut requested_theme = theme;
    let mut active_slice = slice;
    let mut last_metrics = (
        width as f32 / scale.max(1.0),
        height as f32 / scale.max(1.0),
        None,
    );
    let mut pressed = false;
    let mut cursor = CursorTracker::default();
    let mut needs_layout = true;
    let mut needs_paint = true;
    let mut remote_started = false;
    let start = std::time::Instant::now();
    loop {
        let document_space = active_slice.is_some();
        if needs_layout {
            document.handle_messages();
            document.poll(None);
            let now = start.elapsed().as_secs_f64();
            layout.resolve(&mut document, now);
            if probe_dark_contrast {
                probe_dark_contrast = false;
                if has_dark_canvas_contrast_conflict(&document, requested_theme) {
                    effective_theme = CanvasTheme::LIGHT_PAPER;
                    theme_sheet.apply(&mut document, CanvasTheme::LIGHT_PAPER);
                    let (w, h) = document.viewport().window_size;
                    let s = document.viewport().hidpi_scale;
                    let z = (document.viewport().zoom * 100.0).round() as u16;
                    document.set_viewport(viewport(w, h, s, z, false));
                    layout.resolve(&mut document, now);
                } else {
                    effective_theme = requested_theme;
                }
            }
            last_metrics = content_metrics(&document);
            needs_layout = false;
            needs_paint = true;
            cursor.refresh(&mut document, &suppress_redraw, document_space, &updates);
        }
        if needs_paint {
            let (layout_w, layout_h) = document.viewport().window_size;
            let hidpi_scale = document.viewport().hidpi_scale.max(1.0);
            let blitz_scale = document.viewport().scale_f64();
            let (content_width, content_height, overflow_width) = last_metrics;
            let (offset_x, offset_y, paint_w, paint_h) = if let Some(slice) = active_slice {
                let full_w = ((content_width * hidpi_scale).ceil().max(1.0) as u32).max(layout_w);
                let full_h = (content_height * hidpi_scale).ceil().max(1.0) as u32;
                let paint_x = slice.x.min(full_w.saturating_sub(1));
                let paint_y = slice.y.min(full_h.saturating_sub(1));
                let paint_w = slice
                    .width
                    .min(full_w.saturating_sub(paint_x))
                    .clamp(1, MAX_TILE_DIM);
                let paint_h = slice
                    .height
                    .min(full_h.saturating_sub(paint_y))
                    .clamp(1, MAX_TILE_DIM);
                document.set_viewport_scroll(blitz_dom::Point {
                    x: f64::from(paint_x) / blitz_scale,
                    y: f64::from(paint_y) / blitz_scale,
                });
                (paint_x, paint_y, paint_w, paint_h)
            } else {
                (0, 0, layout_w, layout_h)
            };
            if (paint_w, paint_h) != rendered_size {
                renderer.resize(paint_w, paint_h);
                rendered_size = (paint_w, paint_h);
            }
            renderer.reset();
            let [br, bg, bb] = effective_theme.background;
            let canvas_bg = Color::from_rgb8(br, bg, bb);
            let mut pixels = Vec::with_capacity((paint_w as usize) * (paint_h as usize) * 4);
            renderer.render_to_vec(
                |scene| {
                    // Paint the active theme or paper canvas beneath the document so transparent
                    // mail integrates cleanly without leaking arbitrary host pixels.
                    scene.fill(
                        Fill::NonZero,
                        Default::default(),
                        canvas_bg,
                        None,
                        &Rect::new(0., 0., f64::from(paint_w), f64::from(paint_h)),
                    );
                    blitz_paint::paint_scene(
                        scene,
                        &mut document,
                        blitz_scale,
                        paint_w,
                        paint_h,
                        0,
                        0,
                    );
                },
                &mut pixels,
            );
            let image = image::RgbaImage::from_raw(paint_w, paint_h, pixels)
                .context("Invalid Blitz frame")?;
            if updates
                .blocking_send(Update::Frame(RenderedFrame {
                    image,
                    offset_x,
                    offset_y,
                    scale: hidpi_scale,
                    content_width,
                    content_height,
                    overflow_width,
                    background: effective_theme.background,
                }))
                .is_err()
            {
                break;
            }
            needs_paint = false;
            if !remote_started {
                remote_started = true;
                if let Some(ctx) = remote.as_ref()
                    && pending.lock().is_ok_and(|map| !map.is_empty())
                {
                    let fetch_urls = Arc::clone(&urls);
                    let fetch_pending = Arc::clone(&pending);
                    let fetch_route = ctx.route.clone();
                    let fetch_cancelled = Arc::clone(&ctx.cancelled);
                    drop(
                        ctx.scope
                            .spawn_blocking_named("Fetch mail remote images", move || {
                                remote_images::fetch_batch(
                                    fetch_urls,
                                    fetch_pending,
                                    fetch_route,
                                    fetch_cancelled,
                                );
                            }),
                    );
                }
            }
            if updates.is_closed() {
                break;
            }
        }
        if updates.is_closed() {
            break;
        }
        let Some(first) = events.blocking_recv() else {
            break;
        };
        let mut batch = vec![first];
        while let Ok(next) = events.try_recv() {
            match (batch.last_mut(), next) {
                #[cfg(test)]
                (
                    Some(Event::Input(Input::Scroll { dx, dy, x, y })),
                    Event::Input(Input::Scroll {
                        dx: ndx,
                        dy: ndy,
                        x: nx,
                        y: ny,
                    }),
                ) => {
                    *dx += ndx;
                    *dy += ndy;
                    *x = nx;
                    *y = ny;
                }
                (
                    Some(last @ Event::Input(Input::Resize { .. })),
                    next @ Event::Input(Input::Resize { .. }),
                ) => {
                    *last = next;
                }
                (
                    Some(last @ Event::Input(Input::Slice(_))),
                    next @ Event::Input(Input::Slice(_)),
                ) => {
                    *last = next;
                }
                (
                    Some(
                        last @ Event::Input(Input::Pointer {
                            action: Pointer::Move,
                            ..
                        }),
                    ),
                    next @ Event::Input(Input::Pointer {
                        action: Pointer::Move,
                        ..
                    }),
                ) => {
                    *last = next;
                }
                (Some(Event::ResourceReady), Event::ResourceReady) => {}
                (_, next) => batch.push(next),
            }
        }
        let mut shutdown = false;
        for event in batch {
            match event {
                Event::Shutdown => {
                    shutdown = true;
                    break;
                }
                Event::ResourceReady => {
                    needs_layout = true;
                    needs_paint = true;
                }
                Event::Input(Input::Resize {
                    width,
                    height,
                    scale,
                    zoom,
                    theme,
                    slice,
                }) => {
                    let key = (width, height, scale.to_bits(), zoom, theme);
                    if key != current_viewport {
                        let theme_changed = theme != requested_theme;
                        current_viewport = key;
                        requested_theme = theme;
                        if theme_changed {
                            let (next_effective, next_probe) = resolve_theme(theme, theme_support);
                            effective_theme = next_effective;
                            probe_dark_contrast = next_probe;
                            theme_sheet.apply(&mut document, effective_theme);
                        }
                        document.set_viewport(viewport(
                            width,
                            height,
                            scale,
                            zoom,
                            effective_theme.dark,
                        ));
                        needs_layout = true;
                        needs_paint = true;
                    }
                    if slice != active_slice {
                        active_slice = slice;
                        needs_paint = true;
                    }
                }
                Event::Input(Input::Slice(slice)) => {
                    if active_slice != Some(slice) {
                        active_slice = Some(slice);
                        needs_paint = true;
                    }
                }
                Event::Input(Input::Pointer { action, x, y }) => {
                    let document_space = active_slice.is_some();
                    if matches!(action, Pointer::Move) && !pressed {
                        cursor.update_hover(
                            &mut document,
                            &suppress_redraw,
                            x,
                            y,
                            document_space,
                            &updates,
                        );
                        continue;
                    }
                    send_pointer(&mut document, action, x, y, document_space, &mut pressed);
                    cursor.sync_after_pointer(&document, x, y, document_space, &updates);
                    needs_paint = true;
                }
                Event::Input(Input::PointerLeave) => {
                    cursor.clear(&mut document, &suppress_redraw, &updates);
                }
                #[cfg(test)]
                Event::Input(Input::Scroll { dx, dy, x, y }) => {
                    let document_space = active_slice.is_some();
                    let scale = document.viewport().scale_f64();
                    let (_, (page_x, page_y)) = pointer_coords(&document, x, y, document_space);
                    let target = document.hit(page_x, page_y).map(|hit| hit.node_id);
                    // Mail reports viewport travel. Blitz expects content movement.
                    if document.scroll_by(
                        target,
                        -f64::from(dx) / scale,
                        -f64::from(dy) / scale,
                        &mut |_| {},
                    ) {
                        needs_paint = true;
                    }
                    cursor.update_hover(
                        &mut document,
                        &suppress_redraw,
                        x,
                        y,
                        document_space,
                        &updates,
                    );
                }
                Event::Input(Input::Copy) => {
                    if let Some(text) = document.get_selected_text() {
                        let _ = updates.blocking_send(Update::Selection(text));
                    }
                }
                #[cfg(test)]
                Event::Input(Input::Key { key, shift }) => {
                    let document_space = active_slice.is_some();
                    let (_, height) = document.viewport().window_size;
                    let scale = document.viewport().scale_f64();
                    let page = f64::from(height) / scale * 0.9;
                    let delta = match key.as_str() {
                        "Home" => f64::MAX,
                        "End" => -f64::MAX,
                        "PageDown" => -page,
                        "PageUp" => page,
                        " " if shift => page,
                        " " => -page,
                        "ArrowDown" => -40.,
                        "ArrowUp" => 40.,
                        _ => 0.,
                    };
                    if delta != 0. && document.scroll_by(None, 0., delta, &mut |_| {}) {
                        needs_paint = true;
                        cursor.refresh(&mut document, &suppress_redraw, document_space, &updates);
                    }
                }
            }
        }
        if shutdown {
            break;
        }
    }
    if let Some(ctx) = remote {
        ctx.cancelled.store(true, Ordering::Relaxed);
    }
    Ok(())
}
