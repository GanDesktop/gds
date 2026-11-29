use std::sync::Arc;

use gds::{app::Gds, i18n::text_untracked as text};
use tokio::sync::mpsc;
use zgui::{
    prelude::*,
    reactive::{RenderEffect, StoredValue, on_cleanup_local},
};
use zgui_image::ImageBytes;

use crate::{
    engine::{self, Update},
    mailbox::Mailbox,
    reader,
    view_protocol::{Input, Pointer},
};

#[component]
pub(super) fn MailWebView(raw: Arc<[u8]>, remote: bool, mail: Mailbox) -> impl IntoView {
    let surface = NodeRef::new();
    let frame = RwSignal::new_local(None::<ImageBytes>);
    let error = RwSignal::new_local(None::<String>);
    let cursor = RwSignal::new((false, false));
    let tab_links = RwSignal::new((false, false));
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
            });
        }
    });
    on_cleanup_local(move || drop(sizing));
    drop(Gds::current().tasks().spawn_ui(
        "Read message with Servo",
        async move { engine::read(&raw, remote, inputs, updates).await },
        move |result| {
            if let Err(reason) = result
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| format!("{e:#}")))
            {
                error.try_set(Some(reason));
            }
        },
    ));
    drop(zgui::task::spawn_local(async move {
        while let Some(event) = events.recv().await {
            match event {
                Update::Frame(png) => frame.set(Some(ImageBytes::new(png))),
                Update::Link(url) => mail.open_link(&url),
                Update::Selection(value) => reader::copy(value, mail.status),
                Update::Cursor { pointer, text } => cursor.set((pointer, text)),
                Update::TabLinks { next, previous } => tab_links.set((next, previous)),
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
        box(class = "mail-webview", node_ref = surface, tabindex = Focus::Sequential,
            a11y:label = text("mail-original"), class:mail-pointing = move || cursor.get().0,
            class:mail-selecting = move || cursor.get().1,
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
                        "c" => Input::Copy, "a" => Input::SelectAll, _ => return
                    }
                } else if key == "Tab" {
                    let (next, previous) = tab_links.get_untracked();
                    if !(if shift { previous } else { next }) { return; }
                    Input::Key {key, shift}
                } else if matches!(key.as_str(), "PageDown"|"PageUp"|"Home"|"End"|"ArrowDown"|"ArrowUp"|"ArrowLeft"|"ArrowRight"|"Enter"|" ") {
                    Input::Key {key, shift}
                } else { return };
                ev.prevent_default(); ev.stop_propagation(); send(cmd);
            }) {
            image(class = "mail-webview-image", src = move || frame.get().map(|f| f.url()), a11y:label = text("mail-original")) {}
            {move || error.get().map(|reason| AnyView::new(view! { text(class = "mail-error") {{reason}} }))
                .or_else(|| frame.get().is_none().then(|| AnyView::new(view! { text(class = "mail-status") {{text("mail-rendering")}} })))}
        }
    }
}
