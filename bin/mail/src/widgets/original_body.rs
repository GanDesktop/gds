//! Document-owned Blitz surface shared by inbox and local EML readers.
use std::sync::Arc;

use gds::{app::Gds, i18n::text_untracked as text};
use tokio::sync::{mpsc, watch};
use zgui::{
    prelude::*,
    reactive::{RenderEffect, StoredValue, on_cleanup_local},
    surface::{GpuShare, SurfaceConfig, SurfaceEvent, wgpu},
};

use crate::features::render::{self, Input, Pointer, Update};

#[derive(Clone, Copy)]
pub(crate) struct Actions {
    pub open_link: UnsyncCallback<String>,
    pub copy: UnsyncCallback<String>,
    pub adjust_zoom: UnsyncCallback<i8>,
    pub failed: UnsyncCallback<String>,
}

#[component]
pub(crate) fn OriginalBody(
    raw: Arc<[u8]>,
    zoom: RwSignal<u16>,
    visible: Signal<bool, LocalStorage>,
    current: Signal<bool, LocalStorage>,
    actions: Actions,
) -> impl IntoView {
    let surface = NodeRef::new();
    let ready = RwSignal::new(false);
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
        .class("mail-webview-pixels")
        .source(&display)
        .into_view();
    let (requests, inputs) = mpsc::unbounded_channel();
    let (updates, mut events) = mpsc::channel(2);
    let sender = StoredValue::new_local(requests);
    let send = move |input| {
        sender.with_value(|s| {
            let _ = s.send(input);
        });
    };

    let size = surface.observe_border_size();
    let sizing = RenderEffect::new(move |_| {
        if let Some(size) = size.get()
            && size.width.0 >= 1.
            && size.height.0 >= 1.
        {
            send(Input::Resize {
                width: size.width.0.round() as u32,
                height: size.height.0.round() as u32,
                scale: surface.scale().max(1.),
                zoom: zoom.get(),
            });
        }
    });
    on_cleanup_local(move || drop(sizing));
    let scope = Gds::current().tasks().owner_scope("Mail document");
    drop(Gds::current().tasks().spawn_ui(
        "Read message body",
        render::read(scope, raw, inputs, updates),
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
        let mut frame = None;
        let mut device = None;
        let mut texture = None;
        loop {
            tokio::select! {
                changed = devices.changed() => {
                    if changed.is_err() { break; }
                    device = devices.borrow_and_update().clone();
                    texture = None;
                }
                event = events.recv() => match event {
                    Some(Update::Frame(image)) if current.get_untracked() => frame = Some(image),
                    Some(Update::Frame(_)) => continue,
                    Some(Update::Link(url)) => { if current.get_untracked() && visible.get_untracked() { actions.open_link.run(url); } continue; }
                    Some(Update::Selection(value)) => { if current.get_untracked() && visible.get_untracked() { actions.copy.run(value); } continue; }
                    None => break,
                }
            }
            if let (Some(gpu), Some(image)) = (&device, &frame) {
                upload(&display, gpu, &mut texture, image);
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
        box(class = "mail-webview", class:mail-hidden = move || !visible.get(), node_ref = surface, tabindex = Focus::Sequential,
            a11y:role = Role::Document, a11y:label = text("mail-original"), a11y:description=text("mail-read-hint"),
            on:pointer_down = move |ev: &mut EventCx<'_,events::PointerDown>| {
                if ev.button == Some(PointerButton::Primary) {
                    surface.focus(); ev.capture_pointer(); pointer(Pointer::Down,ev.position);
                }
            },
            on:pointer_move = move |ev: &mut EventCx<'_,events::PointerMove>| pointer(Pointer::Move,ev.position),
            on:pointer_up = move |ev: &mut EventCx<'_,events::PointerUp>| {
                if ev.button == Some(PointerButton::Primary) {
                    pointer(Pointer::Up,ev.position); ev.release_pointer();
                }
            },
            on:pointer_cancel = move |_: &mut EventCx<'_,events::PointerCancel>| {
                send(Input::Pointer {action: Pointer::Up, x: -1., y: -1.});
            },
            on:wheel = move |ev: &mut EventCx<'_,events::Wheel>| {
                let (x,y) = local(ev.position);
                let scale = surface.scale().max(1.);
                let (dx,dy) = match ev.delta {
                    ScrollDelta::Lines {x,y} => (x*40.*scale,y*40.*scale),
                    ScrollDelta::Pixels(p) => (p.width.0*scale,p.height.0*scale),
                    _ => return,
                };
                ev.prevent_default(); ev.stop_propagation();
                send(Input::Scroll {dx,dy,x,y});
            },
            on:key_down = move |ev: &mut EventCx<'_,events::KeyDown>| {
                let Some(key) = ev.key.as_str().map(str::to_owned) else { return };
                let shift = ev.modifiers.shift();
                let cmd = if ev.modifiers.control() || ev.modifiers.meta() {
                    match key.to_ascii_lowercase().as_str() {
                        "c" => Input::Copy,
                        "+" | "=" | "-" | "0" => {
                            actions.adjust_zoom.run(match key.as_str() {"-" => -1, "0" => 0, _ => 1});
                            ev.prevent_default(); ev.stop_propagation(); return;
                        }
                        _ => return
                    }
                } else if !ev.modifiers.alt() && matches!(key.as_str(), "PageDown"|"PageUp"|"Home"|"End"|"ArrowDown"|"ArrowUp"|" ") {
                    Input::Key {key, shift}
                } else { return };
                ev.prevent_default(); ev.stop_propagation(); send(cmd);
            }) {
            {pixels}
            {move || (!ready.get()).then(|| view! { text(class = "mail-status") {{text("mail-rendering")}} })}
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
