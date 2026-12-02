//! Floating canvas overlays for inline text annotation editing and staged crop confirmation.

use gds::ui::{
    IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::TextareaFieldProps,
};
use zgui::{component, view};
use zgui_ui_primitives::Binding;

use super::super::{commands::Command, *};

#[component]
pub(super) fn TextAnnotationEditor(
    page: Page,
    value: RwSignal<String, LocalStorage>,
    node: NodeRef,
) -> impl IntoView {
    let fx = RenderEffect::new(move |prev: Option<bool>| {
        let mounted = node.get().is_some();
        if mounted && prev != Some(true) {
            node.focus();
            node.select_all();
        }
        mounted
    });
    on_cleanup_local(move || drop(fx));
    let binding = Binding::controlled(
        Signal::derive_local(move || value.get()),
        move |next: String| {
            value.set(next.clone());
            page.change(|state| {
                state.tool.update_text_draft_content(next);
            });
            page.render();
        },
    );
    let editor = NodeRef::new();
    let measured = editor.observe_border_size();
    let position = Memo::new(move |_| {
        let w = page.window();
        w.paint.track();
        let viewport = w.size.get();
        let lines = value.with(|v| v.split('\n').count() as f32);
        let (width, height) = measured
            .get()
            .map(|size| {
                let scale = editor.scale().max(0.01);
                (size.width.0 / scale, size.height.0 / scale)
            })
            .unwrap_or((248., 112.));
        page.read(|s| {
            use crate::features::edit_canvas::{ActiveInteraction, TextEditTarget};
            let ActiveInteraction::EditingText(draft) = &s.tool.interaction else {
                return Point2::new(0., 0.);
            };
            let anchor = match &draft.target {
                TextEditTarget::New { position } => *position,
                TextEditTarget::Existing { original, .. } => {
                    let bounds = original.visual_bounds();
                    Point2::new(bounds.x, bounds.y)
                }
            };
            let anchor = s.transform.image_to_viewport(anchor);
            let gap = 8.;
            let (x, y) = if anchor.y >= height + 2. * gap {
                (anchor.x, anchor.y - height - gap)
            } else if anchor.x >= width + 2. * gap {
                (anchor.x - width - gap, anchor.y)
            } else {
                (
                    anchor.x,
                    anchor.y + lines * draft.font_size * s.transform.scale * 1.25 + gap,
                )
            };
            Point2::new(
                x.clamp(gap, (viewport.width - width - gap).max(gap)),
                y.clamp(gap, (viewport.height - height - gap).max(gap)),
            )
        })
    });
    let editing_existing = page.read(|s| {
        matches!(
            &s.tool.interaction,
            crate::features::edit_canvas::ActiveInteraction::EditingText(draft)
                if matches!(
                    &draft.target,
                    crate::features::edit_canvas::TextEditTarget::Existing { .. }
                )
        )
    });
    let apply_key = if editing_existing {
        "tool-finish-text"
    } else {
        "tool-commit-text"
    };
    view! {
        column(
            class = "images-text-editor",
            node_ref = editor,
            style:left = move || Some(format!("{}px", position.get().x)),
            style:top = move || Some(format!("{}px", position.get().y)),
        ) {
            TextareaField(
                node_ref = node,
                value = binding,
                label = text("tool-text"),
                placeholder = text("tool-text-placeholder"),
                style:font-family = move || {
                    page.window().version.track();
                    page.read(|s| match &s.tool.interaction {
                        crate::features::edit_canvas::ActiveInteraction::EditingText(draft) => {
                            Some(draft.family.clone())
                        }
                        _ => None,
                    })
                },
            )
            row(class = "images-text-actions") {
                Button(
                    size = ButtonSize::Sm,
                    variant = ButtonVariant::Ghost,
                    on:click = move |_| page.escape(),
                ) {{move || gds::i18n::text("tool-cancel-text")}}
                Button(
                    size = ButtonSize::Sm,
                    on:click = move |_| {
                        page.flush_text();
                        page.focus();
                    },
                ) {{move || gds::i18n::text(apply_key)}}
            }
        }
    }
}

#[component]
pub(super) fn CropActionBar(page: Page) -> impl IntoView {
    let bar = NodeRef::new();
    let measured = bar.observe_border_size();
    let position = Memo::new(move |_| {
        let w = page.window();
        w.version.track();
        w.paint.track();
        let size = w.size.get();
        let width = measured
            .get()
            .map(|sz| sz.width.0 / bar.scale().max(0.01))
            .unwrap_or(300.);
        page.read(|s| {
            let rect = s.tool.staged_crop.map(|r| {
                s.transform
                    .image_rect_to_viewport(crate::shared::geometry::Rect2::new(
                        r.x as f32,
                        r.y as f32,
                        r.width as f32,
                        r.height as f32,
                    ))
            })?;
            let x = rect.x.clamp(8., (size.width - width - 8.).max(8.));
            let y = if rect.y < 38. {
                (rect.y + 6.).clamp(6., (size.height - 40.).max(6.))
            } else {
                (rect.y - 36.).max(6.)
            };
            Some(Point2::new(x, y))
        })
    });
    let visible = Memo::new(move |_| position.get().is_some());
    let busy = Signal::derive_local(move || page.window().busy.get());
    move || {
        visible.get().then(|| {
            view! {
                row(
                    node_ref = bar,
                    class = "images-crop-actions",
                    style:left = move || position.get().map(|p| format!("{}px", p.x)),
                    style:top = move || position.get().map(|p| format!("{}px", p.y)),
                ) {
                    Button(
                        size = ButtonSize::Sm,
                        icon = IconName::Check,
                        disabled = busy,
                        on:click = move |_| page.action(Command::Crop),
                    ) {{move || gds::i18n::text("tool-apply-crop")}}
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Outline,
                        icon = IconName::Copy,
                        disabled = busy,
                        on:click = move |_| page.action(Command::Copy),
                    ) {{move || gds::i18n::text("tool-copy-crop")}}
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Ghost,
                        icon = IconName::X,
                        disabled = busy,
                        on:click = move |_| page.escape(),
                    ) {{move || gds::i18n::text("tool-clear-crop")}}
                }
            }
        })
    }
}
