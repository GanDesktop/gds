//! Layer 3 Layout stories: ResizablePanelGroup, ResizablePanel, ResizableHandle.

use gds::ui::{
    IconName, ResizableHandleProps, ResizableOrientation, ResizablePanelGroupProps,
    ResizablePanelProps, TagProps, TagSize, TagTone,
    button::{ButtonProps, ButtonSize, ButtonVariant},
};
use zgui::{prelude::*, reactive::UnsyncCallback, view};

use crate::stories::{StoryCtx, story_card};

pub fn render_resizable_panels(ctx: StoryCtx) -> AnyView {
    let h_shares = RwSignal::new_local(vec![28.0_f64, 72.0_f64]);
    let v_shares = RwSignal::new_local(vec![58.0_f64, 42.0_f64]);
    let reset_gen = RwSignal::new_local(0_u64);

    let trigger_reset = move || {
        h_shares.set(vec![28.0, 72.0]);
        v_shares.set(vec![58.0, 42.0]);
        reset_gen.update(|g| *g += 1);
        ctx.log("ResizablePanelGroup reset to default shares (28/72 · 58/42)");
    };

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Nested Horizontal & Vertical ResizablePanelGroup",
                "Drag the hairline dividers (or focus them and press arrow keys). Double-click a handle or click Reset to restore default proportions.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        row(class = "cb-row") {
                            box(class = "cb-readout") {
                                {move || {
                                    let h = h_shares.get();
                                    let v = v_shares.get();
                                    format!(
                                        "Horizontal: {:.0}% / {:.0}% · Right Vertical: {:.0}% / {:.0}%",
                                        h.first().copied().unwrap_or(28.0),
                                        h.get(1).copied().unwrap_or(72.0),
                                        v.first().copied().unwrap_or(58.0),
                                        v.get(1).copied().unwrap_or(42.0),
                                    )
                                }}
                            }
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Xs,
                                icon = IconName::RotateCcw,
                                on:click = move |_| trigger_reset(),
                            ) { {"Reset Proportions"} }
                        }
                        {move || {
                            let _ = reset_gen.get();
                            AnyView::new(view! {
                                box(class = "cb-resizable-frame") {
                                    ResizablePanelGroup(
                                        direction = ResizableOrientation::Horizontal,
                                        label = "Workspace split".to_owned(),
                                        on_change = UnsyncCallback::new(move |shares: Vec<f64>| {
                                            h_shares.set(shares);
                                        }),
                                    ) {
                                        ResizablePanel(default_size = 28.0, min_size = 18.0, max_size = 50.0, label = "Navigation".to_owned()) {
                                            column(class = "cb-resizable-pane") {
                                                Tag(tone = TagTone::Primary, size = TagSize::Xs) { {"Sidebar"} }
                                                text(class = "cb-card__desc") { {"min 18% · max 50%"} }
                                            }
                                        }
                                        ResizableHandle(
                                            with_handle = true,
                                            label = "Resize sidebar".to_owned(),
                                            on_reset = UnsyncCallback::new(move |()| trigger_reset()),
                                        )
                                        ResizablePanel(default_size = 72.0, min_size = 40.0, label = "Main Workspace".to_owned()) {
                                            ResizablePanelGroup(
                                                direction = ResizableOrientation::Vertical,
                                                label = "Editor and Console split".to_owned(),
                                                on_change = UnsyncCallback::new(move |shares: Vec<f64>| {
                                                    v_shares.set(shares);
                                                }),
                                            ) {
                                                ResizablePanel(default_size = 58.0, min_size = 25.0, label = "Editor".to_owned()) {
                                                    column(class = "cb-resizable-pane cb-resizable-pane--alt") {
                                                        Tag(tone = TagTone::Success, size = TagSize::Xs) { {"Primary Canvas"} }
                                                        text(class = "cb-card__desc") { {"Nested vertical top pane"} }
                                                    }
                                                }
                                                ResizableHandle(
                                                    with_handle = true,
                                                    label = "Resize console".to_owned(),
                                                    on_reset = UnsyncCallback::new(move |()| trigger_reset()),
                                                )
                                                ResizablePanel(default_size = 42.0, min_size = 20.0, label = "Inspector".to_owned()) {
                                                    column(class = "cb-resizable-pane") {
                                                        Tag(tone = TagTone::Secondary, size = TagSize::Xs) { {"Bottom Drawer / Terminal"} }
                                                        text(class = "cb-card__desc") { {"Double-click divider to reset"} }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            })
                        }}
                    }
                }),
            )}
        }
    })
}
