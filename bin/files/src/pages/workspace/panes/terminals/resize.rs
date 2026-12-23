//! Terminal dock vertical resize handle, workspace resize clamping, and height persistence.

use gds::i18n;
use gds::ui::split::{SplitDividerProps, SplitRange, SplitVariant};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view;

use super::TerminalDock;
use crate::pages::workspace::state::{
    context::Context,
    dock::{Dock, MIN_CONTENT_HEIGHT, MIN_DOCK_HEIGHT},
};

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
    let height_sig = dock.inner.height;
    let workspace_size = dock.inner.workspace_size;
    let dock_for_change = dock.clone();
    let dock_for_commit = dock.clone();
    let ctx_for_commit = ctx.clone();

    let range = Signal::derive_local(move || {
        let available = workspace_size.try_get().map_or(640.0, |(_, h)| h);
        let max_height = (available - MIN_CONTENT_HEIGHT).max(MIN_DOCK_HEIGHT);
        SplitRange::new(MIN_DOCK_HEIGHT, max_height)
    });
    let value = Signal::derive_local(move || {
        range
            .get()
            .clamp(height_sig.try_get().unwrap_or(MIN_DOCK_HEIGHT))
    });
    let resizable = Signal::derive_local(move || max_progress.get() < 0.999);
    let label = Signal::derive_local(|| i18n::text("files-terminal-resize"));

    let on_drag_start = UnsyncCallback::new(move |()| {
        dragging_sig.set(Some((0.0, height_sig.get_untracked())));
    });
    let on_change = UnsyncCallback::new(move |next: f32| {
        let clamped = dock_for_change.clamped_height(next);
        dock_for_change.inner.height.set(clamped);
    });
    let on_commit = UnsyncCallback::new(move |committed: f32| {
        dragging_sig.set(None);
        let available = dock_for_commit.inner.workspace_size.get_untracked().1;
        let content_h = (available - committed).max(MIN_CONTENT_HEIGHT);
        ctx_for_commit.edit_preferences(|prefs| {
            prefs.files.terminal_content_height = Some(content_h);
        });
    });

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
            attr:data-dragging = move || dragging_sig.get().is_some().then(|| "true".to_owned()),
        ) {
            box(class = "gds-files-terminal-handle__bg", a11y:hidden = true) {
                box(
                    class = "gds-files-terminal-handle__bg-left",
                    style:width = move || Some(format!("{:.2}px", sidebar_width.get())),
                ) {}
                box(class = "gds-files-terminal-handle__bg-right") {}
            }
            SplitDivider(
                value = value,
                range = range,
                variant = SplitVariant::Hairline,
                resizable = resizable,
                label = label,
                on_drag_start = Some(on_drag_start),
                on_change = on_change,
                on_commit = Some(on_commit),
                class = "gds-files-terminal-handle__divider",
            )
        }
    })
}
