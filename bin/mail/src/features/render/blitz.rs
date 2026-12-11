//! In-process mail reader. Only prepared, inert mail HTML reaches Blitz.
mod layout;

#[cfg(test)]
mod tests;

use super::{Input, LINK_BASE, Pointer, Update, presentation::Prepared};
use anyhow::{Context, Result};
use anyrender::PaintScene;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use blitz_dom::{Document, DocumentConfig};
use blitz_html::{HtmlDocument, HtmlProvider};
use blitz_traits::{
    events::{
        BlitzPointerEvent, BlitzPointerId, MouseEventButton, MouseEventButtons, PointerCoords,
        UiEvent,
    },
    navigation::{NavigationOptions, NavigationProvider},
    net::{NetHandler, NetProvider, Request},
    shell::{ColorScheme, Viewport},
};
use std::sync::Arc;
use tokio::sync::mpsc;
use zgui::scene::peniko::{Color, Fill, kurbo::Rect};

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

// The MIME preparer has already validated and size-limited embedded images.
// External resources never reach the network from the reader.
struct EmbeddedImages;
impl NetProvider for EmbeddedImages {
    fn fetch(&self, _: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.as_str();
        if let Some((kind, data)) = url.split_once(',')
            && kind.starts_with("data:image/")
            && kind.ends_with(";base64")
            && let Ok(bytes) = STANDARD.decode(data)
        {
            handler.bytes(url.to_owned(), bytes.into());
        }
    }
}

fn viewport(width: u32, height: u32, scale: f32, zoom: u16) -> Viewport {
    let mut viewport = Viewport::new(width, height, scale, ColorScheme::Light);
    viewport.zoom = f32::from(zoom) / 100.;
    viewport
}

fn send_pointer(document: &mut HtmlDocument, action: Pointer, x: f32, y: f32, pressed: &mut bool) {
    match action {
        Pointer::Down => *pressed = true,
        Pointer::Up => *pressed = false,
        Pointer::Move => {}
    }
    let scale = document.viewport().scale();
    let (x, y) = (x / scale, y / scale);
    let scroll = document.viewport_scroll();
    let pointer = BlitzPointerEvent {
        id: BlitzPointerId::Mouse,
        is_primary: true,
        coords: PointerCoords {
            screen_x: x,
            screen_y: y,
            client_x: x,
            client_y: y,
            page_x: x + scroll.x as f32,
            page_y: y + scroll.y as f32,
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

pub(super) fn read(
    prepared: Prepared,
    width: u32,
    height: u32,
    scale: f32,
    zoom: u16,
    mut inputs: mpsc::UnboundedReceiver<Input>,
    updates: mpsc::Sender<Update>,
) -> Result<()> {
    let config = DocumentConfig {
        viewport: Some(viewport(width, height, scale, zoom)),
        html_parser_provider: Some(Arc::new(HtmlProvider)),
        navigation_provider: Some(Arc::new(MessageLinks {
            targets: prepared.links,
            updates: updates.clone(),
        })),
        net_provider: Some(Arc::new(EmbeddedImages)),
        ..Default::default()
    };
    let mut document = HtmlDocument::from_html(&prepared.html, config);
    let mut layout = layout::MailLayout::new(&mut document);
    let mut pressed = false;
    let start = std::time::Instant::now();
    loop {
        document.poll(None);
        let now = start.elapsed().as_secs_f64();
        layout.resolve(&mut document, now);
        let (width, height) = document.viewport().window_size;
        let scale = document.viewport().scale_f64();
        let pixels = anyrender::render_to_buffer::<anyrender_vello_cpu::VelloCpuImageRenderer, _>(
            |scene| {
                // The prepared document uses a light color scheme. Paint its canvas
                // beneath the document so transparent mail cannot expose the host theme.
                scene.fill(
                    Fill::NonZero,
                    Default::default(),
                    Color::WHITE,
                    None,
                    &Rect::new(0., 0., f64::from(width), f64::from(height)),
                );
                blitz_paint::paint_scene(scene, &mut document, scale, width, height, 0, 0);
            },
            width,
            height,
        );
        let image =
            image::RgbaImage::from_raw(width, height, pixels).context("Invalid Blitz frame")?;
        if updates.blocking_send(Update::Frame(image)).is_err() {
            break;
        }
        let Some(input) = inputs.blocking_recv() else {
            break;
        };
        match input {
            Input::Resize {
                width,
                height,
                scale,
                zoom,
            } => document.set_viewport(viewport(width, height, scale, zoom)),
            Input::Pointer { action, x, y } => {
                send_pointer(&mut document, action, x, y, &mut pressed)
            }
            Input::Scroll { dx, dy, x, y } => {
                let scroll = document.viewport_scroll();
                let target = document
                    .hit(
                        x / scale as f32 + scroll.x as f32,
                        y / scale as f32 + scroll.y as f32,
                    )
                    .map(|hit| hit.node_id);
                // Mail reports viewport travel. Blitz expects content movement.
                document.scroll_by(
                    target,
                    -f64::from(dx) / scale,
                    -f64::from(dy) / scale,
                    &mut |_| {},
                );
            }
            Input::Copy => {
                if let Some(text) = document.get_selected_text() {
                    let _ = updates.blocking_send(Update::Selection(text));
                }
            }
            Input::Key { key, shift } => {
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
                document.scroll_viewport_by(0., delta);
            }
        }
    }
    Ok(())
}
