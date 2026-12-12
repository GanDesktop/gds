//! Document-owned Blitz surface shared by inbox and local EML readers.
use std::{cell::Cell, sync::Arc};

use gds::{app::Gds, i18n::text_untracked as text};
use tokio::sync::{mpsc, watch};
use zgui::{
    geom::{DevicePx, Point},
    prelude::*,
    reactive::{RenderEffect, StoredValue, on_cleanup_local},
    surface::{GpuShare, SurfaceConfig, SurfaceEvent, wgpu},
    view::{ScrollBehavior, ScrollTarget},
    vocab::ScrollDelta,
};

use crate::features::render::{
    self, CanvasTheme, Input, MAX_TILE_DIM, Options, PaintSlice, Pointer, RenderedFrame, Update,
};

/// Extra margin painted above/below and left/right of the visible reading window (in CSS pixels)
/// so short scrolls stay on the GPU compositor without triggering a CPU Blitz repaint.
const OVERSCAN_CSS: f32 = 256.0;
/// Distance from an un-clamped tile edge (in CSS pixels) at which we prefetch the next slice.
const REPAINT_MARGIN_CSS: f32 = 64.0;

#[derive(Clone, Copy, PartialEq)]
struct FrameBox {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

#[derive(Clone, Copy, PartialEq)]
struct DocMetrics {
    content_width: f32,
    content_height: f32,
    overflow_width: Option<f32>,
}

impl DocMetrics {
    fn differs_from(self, other: Self) -> bool {
        (self.content_width - other.content_width).abs() >= 1.0
            || (self.content_height - other.content_height).abs() >= 1.0
            || match (self.overflow_width, other.overflow_width) {
                (Some(a), Some(b)) => (a - b).abs() >= 1.0,
                (None, None) => false,
                _ => true,
            }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ViewState {
    pub zoom: RwSignal<u16>,
    pub theme: Signal<CanvasTheme, LocalStorage>,
    pub visible: Signal<bool, LocalStorage>,
    pub current: Signal<bool, LocalStorage>,
}

#[derive(Clone, Copy)]
pub(crate) struct Actions {
    pub open_link: UnsyncCallback<String>,
    pub copy: UnsyncCallback<String>,
    pub adjust_zoom: UnsyncCallback<i8>,
    pub failed: UnsyncCallback<String>,
}

fn compute_tile(
    vis_start: f32,
    vis_end: f32,
    full: u32,
    overscan: f32,
    max_dim: u32,
) -> (u32, u32) {
    let full = full.max(1);
    let max_dim = max_dim.max(1);
    if full <= max_dim && (vis_end - vis_start + 2.0 * overscan) >= full as f32 {
        return (0, full);
    }
    let full_f = full as f32;
    let clamped_start = vis_start.clamp(0.0, full_f);
    let clamped_end = vis_end.clamp(clamped_start, full_f);
    let mut start = (clamped_start - overscan).max(0.0);
    let mut end = (clamped_end + overscan).min(full_f);
    let max_f = max_dim as f32;
    if end - start > max_f {
        let center = (clamped_start + clamped_end) * 0.5;
        start = (center - max_f * 0.5).clamp(0.0, (full_f - max_f).max(0.0));
        end = (start + max_f).min(full_f);
    }
    let origin = start.floor() as u32;
    let len = (end.ceil() as u32).saturating_sub(origin).clamp(1, max_dim);
    (origin, len)
}

fn tile_covers(
    tile_origin: u32,
    tile_len: u32,
    vis_start: f32,
    vis_end: f32,
    full: u32,
    margin: f32,
) -> bool {
    let full = full.max(1);
    let full_f = full as f32;
    let vis_start = vis_start.clamp(0.0, full_f);
    let vis_end = vis_end.clamp(vis_start, full_f);
    let tile_start = tile_origin as f32;
    let tile_end = (tile_origin.saturating_add(tile_len)) as f32;
    let start_ok = tile_origin == 0 || tile_start <= (vis_start - margin).max(0.0);
    let end_ok =
        tile_origin.saturating_add(tile_len) >= full || tile_end >= (vis_end + margin).min(full_f);
    start_ok && end_ok
}

/// Convert device pixels to CSS pixels floored to 0.01px so pinned containers never exceed
/// their scrollport width due to HiDPI fractional rounding.
pub(crate) fn css_px_floor(device_px: f32, scale: f32) -> f32 {
    let css = device_px / scale.max(1.0);
    (css * 100.0).floor() / 100.0
}

/// Map `Shift + Mouse Wheel` vertical deltas to horizontal scrolling on the reading viewport.
pub(crate) fn handle_shift_wheel(scroll_host: NodeRef, ev: &mut EventCx<'_, events::Wheel>) {
    if !ev.modifiers.shift() || ev.modifiers.control() || ev.modifiers.meta() || ev.modifiers.alt()
    {
        return;
    }
    let scale = scroll_host.scale().max(1.0);
    let dx = match ev.delta {
        ScrollDelta::Lines { x, y } if x.abs() <= 0.001 && y.abs() > 0.001 => y * 48.0 * scale,
        ScrollDelta::Pixels(pixels)
            if pixels.width.0.abs() <= 0.001 && pixels.height.0.abs() > 0.001 =>
        {
            pixels.height.0 * scale
        }
        _ => return,
    };
    scroll_host.scroll_to(
        ScrollTarget::By(Point::new(DevicePx(dx), DevicePx(0.0))),
        ScrollBehavior::Instant,
    );
    ev.prevent_default();
    ev.stop_propagation();
}

#[component]
pub(crate) fn OriginalBody(
    raw: Arc<[u8]>,
    scroll_host: NodeRef,
    width_host: NodeRef,
    options: Options,
    view: ViewState,
    actions: Actions,
) -> impl IntoView {
    let ViewState {
        zoom,
        theme,
        visible,
        current,
    } = view;
    let surface = NodeRef::new();
    let ready = RwSignal::new(false);
    let cursor = RwSignal::new("default");
    let doc_size = RwSignal::new_local(None::<DocMetrics>);
    let canvas_bg = RwSignal::new_local(None::<[u8; 3]>);
    let frame_box = RwSignal::new_local(None::<FrameBox>);
    let display = SurfaceHandle::new(SurfaceConfig {
        premultiplied: false,
        ..Default::default()
    });
    let (set_device, mut devices) = watch::channel(None);
    display.set_events(move |event| match event {
        SurfaceEvent::Attached { gpu, .. } | SurfaceEvent::DeviceLost { gpu } => {
            set_device.send_replace(Some(gpu));
        }
        SurfaceEvent::Detached => {
            set_device.send_replace(None);
        }
        _ => {}
    });
    let pixels = zgui::elements::surface()
        .class("mail-webview-surface")
        .source(&display)
        .into_view();
    let (requests, inputs) = mpsc::unbounded_channel();
    let (updates, mut events) = mpsc::channel(4);
    let sender = StoredValue::new_local(requests);
    let send = move |input| {
        sender.with_value(|s| {
            let _ = s.send(input);
        });
    };

    let measure_size = width_host.observe_border_size();
    let scroll_size = scroll_host.observe_border_size();
    let vscroll = scroll_host.observe_scroll();
    let last_layout = Cell::new(None::<(u32, u32, u32, u16, CanvasTheme)>);
    let last_slice = Cell::new(None::<PaintSlice>);
    let sizing = RenderEffect::new(move |_| {
        if !visible.get() {
            return;
        }
        let Some(avail) = measure_size.get() else {
            return;
        };
        if avail.width.0 < 1.0 {
            return;
        }
        let scroll_pos = vscroll.get();
        let scale = width_host.scale().max(1.0);
        let layout_w = avail.width.0.round().max(1.0) as u32;
        let layout_h = scroll_size
            .get()
            .map(|s| s.height.0)
            .filter(|h| *h >= 1.0)
            .or_else(|| {
                (scroll_pos.scrollport.height.0 >= 1.0).then_some(scroll_pos.scrollport.height.0)
            })
            .unwrap_or(600.0 * scale)
            .round()
            .max(1.0) as u32;
        let z = zoom.get();
        let canvas_theme = theme.get();
        let overscan = (OVERSCAN_CSS * scale).round();
        let margin = (REPAINT_MARGIN_CSS * scale).round();

        let (full_w, full_h) = if let Some(metrics) = doc_size.get() {
            (
                ((metrics.content_width * scale).ceil().max(1.0) as u32).max(layout_w),
                (metrics.content_height * scale).ceil().max(1.0) as u32,
            )
        } else {
            (
                layout_w,
                layout_h
                    .saturating_add((overscan as u32).saturating_mul(2))
                    .min(MAX_TILE_DIM),
            )
        };

        let (vis_x0, vis_x1, vis_y0, vis_y1) =
            match (scroll_host.window_bounds(), surface.window_bounds()) {
                (Some(sb), Some(db)) if sb.size.width.0 >= 1.0 && sb.size.height.0 >= 1.0 => {
                    let port_w = if scroll_pos.scrollport.width.0 >= 1.0 {
                        scroll_pos.scrollport.width.0
                    } else {
                        sb.size.width.0
                    };
                    let port_h = if scroll_pos.scrollport.height.0 >= 1.0 {
                        scroll_pos.scrollport.height.0
                    } else {
                        sb.size.height.0
                    };
                    let x0 = (sb.origin.x.0 - db.origin.x.0).max(0.0);
                    let x1 = (sb.origin.x.0 + port_w - db.origin.x.0).max(x0);
                    let y0 = (sb.origin.y.0 - db.origin.y.0).max(0.0);
                    let y1 = (sb.origin.y.0 + port_h - db.origin.y.0).max(y0);
                    (x0, x1, y0, y1)
                }
                _ => (0.0, layout_w as f32, 0.0, layout_h as f32),
            };

        let layout_key = (
            layout_w,
            layout_h,
            (scale * 100.0).round() as u32,
            z,
            canvas_theme,
        );
        let layout_changed = last_layout.get() != Some(layout_key);

        if !layout_changed && (vis_y0 >= full_h as f32 || vis_y1 <= 0.0) {
            return;
        }

        let needs_slice = layout_changed
            || last_slice.get().is_none_or(|tile| {
                !tile_covers(tile.x, tile.width, vis_x0, vis_x1, full_w, margin)
                    || !tile_covers(tile.y, tile.height, vis_y0, vis_y1, full_h, margin)
            });

        if !needs_slice {
            return;
        }

        let (req_w_full, req_h_full) = if layout_changed {
            (
                full_w.max(layout_w),
                full_h.max(
                    layout_h
                        .saturating_add((overscan as u32).saturating_mul(2))
                        .min(MAX_TILE_DIM),
                ),
            )
        } else {
            (full_w, full_h)
        };
        let (req_x, req_w) = compute_tile(vis_x0, vis_x1, req_w_full, overscan, MAX_TILE_DIM);
        let (req_y, req_h) = compute_tile(vis_y0, vis_y1, req_h_full, overscan, MAX_TILE_DIM);
        let slice = PaintSlice {
            x: req_x,
            y: req_y,
            width: req_w,
            height: req_h,
        };
        last_slice.set(Some(slice));
        if layout_changed {
            last_layout.set(Some(layout_key));
            send(Input::Resize {
                width: layout_w,
                height: layout_h,
                scale,
                zoom: z,
                theme: canvas_theme,
                slice: Some(slice),
            });
        } else {
            send(Input::Slice(slice));
        }
    });
    on_cleanup_local(move || drop(sizing));
    let scope = Gds::current().tasks().owner_scope("Mail document");
    drop(Gds::current().tasks().spawn_ui(
        "Read message body",
        render::read(scope, raw, options, inputs, updates),
        move |result| {
            if let Err(reason) = result
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| format!("{e:#}")))
                && current.get_untracked()
            {
                actions.failed.run(reason);
            }
        },
    ));
    drop(zgui::task::spawn_local(async move {
        // Retain the last complete frame for an attach or a replacement GPU device.
        let mut frame: Option<RenderedFrame> = None;
        let mut device = None;
        let mut texture = None;
        loop {
            tokio::select! {
                changed = devices.changed() => {
                    if changed.is_err() { break; }
                    device = devices.borrow_and_update().clone();
                    texture = None;
                }
                event = events.recv() => {
                    let Some(mut pending) = event else {
                        break;
                    };
                    let mut got_frame = false;
                    loop {
                        match pending {
                            Update::Frame(rendered) if current.get_untracked() => {
                                let next_size = DocMetrics {
                                    content_width: rendered.content_width,
                                    content_height: rendered.content_height,
                                    overflow_width: rendered.overflow_width,
                                };
                                let prev = doc_size.get_untracked();
                                if prev.is_none_or(|p| p.differs_from(next_size)) {
                                    doc_size.set(Some(next_size));
                                }
                                let inv = 1.0 / rendered.scale.max(1.0);
                                let next_box = FrameBox {
                                    left: rendered.offset_x as f32 * inv,
                                    top: rendered.offset_y as f32 * inv,
                                    width: rendered.image.width() as f32 * inv,
                                    height: rendered.image.height() as f32 * inv,
                                };
                                if frame_box.get_untracked() != Some(next_box) {
                                    frame_box.set(Some(next_box));
                                }
                                if canvas_bg.get_untracked() != Some(rendered.background) {
                                    canvas_bg.set(Some(rendered.background));
                                }
                                frame = Some(rendered);
                                got_frame = true;
                            }
                            Update::Frame(_) => {}
                            Update::Cursor(next) => {
                                if current.get_untracked()
                                    && visible.get_untracked()
                                    && cursor.get_untracked() != next
                                {
                                    cursor.set(next);
                                }
                            }
                            Update::Link(url) => {
                                if current.get_untracked() && visible.get_untracked() {
                                    actions.open_link.run(url);
                                }
                            }
                            Update::Selection(value) => {
                                if current.get_untracked() && visible.get_untracked() {
                                    actions.copy.run(value);
                                }
                            }
                        }
                        match events.try_recv() {
                            Ok(next) => pending = next,
                            Err(_) => break,
                        }
                    }
                    if !got_frame {
                        continue;
                    }
                }
            }
            if let (Some(gpu), Some(rendered)) = (&device, &frame) {
                upload(&display, gpu, &mut texture, &rendered.image);
                if !ready.get_untracked() {
                    ready.set(true);
                }
            }
        }
    }));

    let local = move |position: zgui::geom::Point<zgui::geom::CssPx, zgui::geom::Css>| {
        let rect = surface.window_bounds().unwrap_or_default();
        let scale = surface.scale().max(1.);
        (
            position.x.0 * scale - rect.origin.x.0,
            position.y.0 * scale - rect.origin.y.0,
        )
    };
    let pointer = move |action, position| {
        let (x, y) = local(position);
        send(Input::Pointer { action, x, y });
    };
    view! {
        box(
            class = "mail-webview-viewport",
            class:mail-hidden = move || !visible.get(),
        ) {
            box(
                class = "mail-webview",
                class:mail-webview-loading = move || !ready.get(),
                node_ref = surface,
                tabindex = Focus::Sequential,
                style:width = move || {
                    let avail_w = measure_size.get().map(|s| s.width.0).filter(|w| *w >= 1.0)?;
                    let avail_css = css_px_floor(avail_w, width_host.scale().max(1.0));
                    let target_css = doc_size
                        .get()
                        .and_then(|m| m.overflow_width)
                        .filter(|cw| *cw > avail_css + 1.0)
                        .unwrap_or(avail_css);
                    Some(format!("{target_css:.2}px"))
                },
                style:height = move || {
                    doc_size
                        .get()
                        .map(|metrics| format!("{:.0}px", metrics.content_height))
                },
                style:background_color = move || {
                    canvas_bg
                        .get()
                        .map(|[r, g, b]| format!("#{r:02x}{g:02x}{b:02x}"))
                },
                style:cursor = move || Some(cursor.get().to_owned()),
                a11y:role = Role::Document,
                a11y:label = text("mail-original"),
                a11y:description = text("mail-read-hint"),
                on:pointer_enter = move |ev: &mut EventCx<'_, events::PointerEnter>| {
                    pointer(Pointer::Move, ev.position);
                },
                on:pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
                    if ev.button == Some(PointerButton::Primary) {
                        surface.focus();
                        ev.capture_pointer();
                        pointer(Pointer::Down, ev.position);
                    }
                },
                on:pointer_move = move |ev: &mut EventCx<'_, events::PointerMove>| {
                    pointer(Pointer::Move, ev.position);
                },
                on:pointer_up = move |ev: &mut EventCx<'_, events::PointerUp>| {
                    if ev.button == Some(PointerButton::Primary) {
                        pointer(Pointer::Up, ev.position);
                        ev.release_pointer();
                    }
                },
                on:pointer_leave = move |_: &mut EventCx<'_, events::PointerLeave>| {
                    if cursor.get_untracked() != "default" {
                        cursor.set("default");
                    }
                    send(Input::PointerLeave);
                },
                on:pointer_cancel = move |_: &mut EventCx<'_, events::PointerCancel>| {
                    if cursor.get_untracked() != "default" {
                        cursor.set("default");
                    }
                    send(Input::Pointer {
                        action: Pointer::Up,
                        x: -1.,
                        y: -1.,
                    });
                    send(Input::PointerLeave);
                },
                on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                    let Some(key) = ev.key.as_str().map(str::to_owned) else {
                        return;
                    };
                    let shift = ev.modifiers.shift();
                    if ev.modifiers.control() || ev.modifiers.meta() {
                        match key.to_ascii_lowercase().as_str() {
                            "c" => {
                                ev.prevent_default();
                                ev.stop_propagation();
                                send(Input::Copy);
                            }
                            "+" | "=" | "-" | "0" => {
                                actions.adjust_zoom.run(match key.as_str() {
                                    "-" => -1,
                                    "0" => 0,
                                    _ => 1,
                                });
                                ev.prevent_default();
                                ev.stop_propagation();
                            }
                            _ => {}
                        }
                        return;
                    }
                    if ev.modifiers.alt() {
                        return;
                    }
                    let scale = scroll_host.scale().max(1.0);
                    let pos = vscroll.get_untracked();
                    let page = (pos.scrollport.height.0 * 0.9).max(120.0 * scale);
                    let step = 40.0 * scale;
                    match key.as_str() {
                        "Home" => {
                            scroll_host.scroll_to(
                                ScrollTarget::Offset(Point::new(pos.offset.x, DevicePx(0.0))),
                                ScrollBehavior::Instant,
                            );
                        }
                        "End" => {
                            scroll_host.scroll_to(
                                ScrollTarget::Offset(Point::new(
                                    pos.offset.x,
                                    pos.content_size.height,
                                )),
                                ScrollBehavior::Instant,
                            );
                        }
                        "PageDown" => {
                            scroll_host.scroll_to(
                                ScrollTarget::By(Point::new(DevicePx(0.0), DevicePx(page))),
                                ScrollBehavior::Instant,
                            );
                        }
                        "PageUp" => {
                            scroll_host.scroll_to(
                                ScrollTarget::By(Point::new(DevicePx(0.0), DevicePx(-page))),
                                ScrollBehavior::Instant,
                            );
                        }
                        " " => {
                            let dy = if shift { -page } else { page };
                            scroll_host.scroll_to(
                                ScrollTarget::By(Point::new(DevicePx(0.0), DevicePx(dy))),
                                ScrollBehavior::Instant,
                            );
                        }
                        "ArrowDown" => {
                            scroll_host.scroll_to(
                                ScrollTarget::By(Point::new(DevicePx(0.0), DevicePx(step))),
                                ScrollBehavior::Instant,
                            );
                        }
                        "ArrowUp" => {
                            scroll_host.scroll_to(
                                ScrollTarget::By(Point::new(DevicePx(0.0), DevicePx(-step))),
                                ScrollBehavior::Instant,
                            );
                        }
                        "ArrowRight" => {
                            scroll_host.scroll_to(
                                ScrollTarget::By(Point::new(DevicePx(step), DevicePx(0.0))),
                                ScrollBehavior::Instant,
                            );
                        }
                        "ArrowLeft" => {
                            scroll_host.scroll_to(
                                ScrollTarget::By(Point::new(DevicePx(-step), DevicePx(0.0))),
                                ScrollBehavior::Instant,
                            );
                        }
                        _ => return,
                    }
                    ev.prevent_default();
                    ev.stop_propagation();
                },
            ) {
                box(
                    class = "mail-webview-pixels",
                    style:left = move || frame_box.get().map(|b| format!("{:.2}px", b.left)),
                    style:top = move || frame_box.get().map(|b| format!("{:.2}px", b.top)),
                    style:width = move || frame_box.get().map(|b| format!("{:.2}px", b.width)),
                    style:height = move || frame_box.get().map(|b| format!("{:.2}px", b.height)),
                ) {
                    {pixels}
                }
                {move || (!ready.get()).then(|| view! { text(class = "mail-status") {{text("mail-rendering")}} })}
            }
        }
    }
}

/// Update the texture on the compositor's queue, then damage the surface. The last
/// complete texture stays attached while the next frame is painted.
fn upload(
    display: &SurfaceHandle,
    gpu: &GpuShare,
    slot: &mut Option<Arc<wgpu::Texture>>,
    image: &image::RgbaImage,
) {
    let size = wgpu::Extent3d {
        width: image.width(),
        height: image.height(),
        depth_or_array_layers: 1,
    };
    slot.take_if(|texture| texture.size() != size);
    let texture = slot.get_or_insert_with(|| {
        Arc::new(gpu.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("Mail document"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        }))
    });
    gpu.queue().write_texture(
        texture.as_image_copy(),
        image.as_raw(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.width * 4),
            rows_per_image: None,
        },
        size,
    );
    display.present(Arc::clone(texture));
}
