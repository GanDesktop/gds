//! Terminal dock vertical resize handle, workspace resize clamping, and height persistence.

use gds::i18n;
use zgui::prelude::*;
use zgui::reactive::Signal;
use zgui::view;
use zgui::view::{EventCx, events};
use zgui::vocab::{Key, NamedKey, PointerButton, Role};

use super::TerminalDock;
use crate::pages::workspace::state::{
    context::Context,
    dock::{Dock, MIN_CONTENT_HEIGHT, MIN_DOCK_HEIGHT},
};

const KEYBOARD_RESIZE_STEP: f32 = 16.0;

impl TerminalDock<'_> {
    pub(in crate::pages::workspace) fn terminal_workspace_resized(
        &self,
        width: f32,
        available: f32,
    ) {
        if self.0.services().terminals.inner.sealed.get() {
            return;
        }
        let _ = self
            .0
            .services()
            .terminals
            .inner
            .workspace_size
            .try_set((width.max(320.0), available.max(MIN_DOCK_HEIGHT)));
        if let Some(content_height) = self
            .0
            .services()
            .preferences
            .snapshot()
            .files
            .terminal_content_height
        {
            if available > MIN_CONTENT_HEIGHT + MIN_DOCK_HEIGHT {
                let target = self
                    .0
                    .services()
                    .terminals
                    .clamped_height((available - content_height).max(MIN_DOCK_HEIGHT));
                let _ = self.0.services().terminals.inner.height.try_set(target);
            }
        } else if let Some(cur_h) = self.0.services().terminals.inner.height.try_get_untracked() {
            let clamped = self.0.services().terminals.clamped_height(cur_h);
            let _ = self.0.services().terminals.inner.height.try_set(clamped);
        }
    }
}

pub(super) fn render_resize_handle(
    ctx: &Context,
    dock: &Dock,
    max_progress: Signal<f32, LocalStorage>,
    sidebar_width: Signal<f32, LocalStorage>,
) -> AnyView {
    let dragging_sig = dock.inner.dragging;
    let dock_for_drag = dock.clone();
    let dock_for_move = dock.clone();
    let dock_for_up = dock.clone();
    let dock_for_cancel = dock.clone();
    let dock_for_key_resize = dock.clone();
    let ctx_for_commit = ctx.clone();
    let ctx_for_cancel = ctx.clone();
    let ctx_for_key_resize = ctx.clone();

    let on_handle_pointer_down = move |ev: &mut EventCx<'_, events::PointerDown>| {
        if ev.button != Some(PointerButton::Primary) {
            return;
        }
        ev.capture_pointer();
        ev.stop_propagation();
        ev.prevent_default();
        dragging_sig.set(Some((
            ev.position.y.0,
            dock_for_drag.inner.height.get_untracked(),
        )));
    };

    let on_handle_pointer_move = move |ev: &mut EventCx<'_, events::PointerMove>| {
        if let Some((start_y, start_h)) = dragging_sig.get_untracked() {
            let delta = start_y - ev.position.y.0;
            let next = dock_for_move.clamped_height(start_h + delta);
            dock_for_move.inner.height.set(next);
        }
    };

    let finish_resize = move |ctx: &Context, dock: &Dock| {
        if dragging_sig.get_untracked().is_some() {
            dragging_sig.set(None);
            let available = dock.inner.workspace_size.get_untracked().1;
            let h = dock.inner.height.get_untracked();
            let content_h = (available - h).max(MIN_CONTENT_HEIGHT);
            ctx.edit_preferences(|prefs| {
                prefs.files.terminal_content_height = Some(content_h);
            });
        }
    };

    AnyView::new(view! {
        box(
            class = "gds-files-terminal-handle-slot",
            style:display = move || {
                if max_progress.get() >= 0.999 {
                    Some("none".to_owned())
                } else {
                    Some("flex".to_owned())
                }
            },
            tabindex = Focus::Sequential,
            a11y:role = Role::Slider,
            a11y:label = move || i18n::text("files-terminal-resize"),
            attr:data-dragging = move || dragging_sig.get().is_some().then(|| "true".to_owned()),
            on:pointer_down = on_handle_pointer_down,
            on:pointer_move = on_handle_pointer_move,
            on:pointer_up = move |ev| {
                ev.release_pointer();
                finish_resize(&ctx_for_commit, &dock_for_up);
            },
            on:pointer_cancel = move |ev| {
                ev.release_pointer();
                finish_resize(&ctx_for_cancel, &dock_for_cancel);
            },
            on:key_down = move |ev| {
                let step = match &ev.key {
                    Key::Named(NamedKey::ArrowUp) => Some(KEYBOARD_RESIZE_STEP),
                    Key::Named(NamedKey::ArrowDown) => Some(-KEYBOARD_RESIZE_STEP),
                    _ => None,
                };
                if let Some(delta) = step {
                    let next = dock_for_key_resize.clamped_height(
                        dock_for_key_resize.inner.height.get_untracked() + delta,
                    );
                    dock_for_key_resize.inner.height.set(next);
                    let available = dock_for_key_resize.inner.workspace_size.get_untracked().1;
                    let content_h = (available - next).max(MIN_CONTENT_HEIGHT);
                    ctx_for_key_resize.edit_preferences(|prefs| {
                        prefs.files.terminal_content_height = Some(content_h);
                    });
                    ev.prevent_default();
                    ev.stop_propagation();
                }
            },
        ) {
            box(class = "gds-files-terminal-handle__bg", a11y:hidden = true) {
                box(
                    class = "gds-files-terminal-handle__bg-left",
                    style:width = move || Some(format!("{:.2}px", sidebar_width.get())),
                ) {}
                box(class = "gds-files-terminal-handle__bg-right") {}
            }
            box(class = "gds-files-terminal-handle__line") {}
        }
    })
}
