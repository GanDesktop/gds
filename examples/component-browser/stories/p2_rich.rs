//! Interactive stories for Progress, RingProgress, Skeleton, LoadingOverlay, SelectableText,
//! and MarkdownView.

use gds::ui::{
    CardContentProps, CardDescriptionProps, CardHeaderProps, CardProps, CardTitleProps, IconName,
    LoadingOverlayProps, MarkdownViewProps, ProgressProps, ProgressSize, ProgressTone,
    RingProgressProps, SelectableTextProps, SkeletonProps, SkeletonTextProps, SkeletonVariant,
    TagProps, TagSize, TagTone,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::TextareaFieldProps,
};
use zgui::{prelude::*, reactive::UnsyncCallback, view};
use zgui_ui_primitives::Binding;

use super::{StoryCtx, story_card};

const SAMPLE_MARKDOWN: &str = r#"# GDS Release Checklist

Native desktop **MarkdownView** with *drag selection*, ~~strikethrough~~, inline `user-select: text`, and validated links like [GanDesktop on GitHub](https://github.com/GanDesktop/gds).

> Unsafe links such as [blocked script](javascript:alert(1)) degrade to inert plain text automatically.

### Task Progress
- [x] Analytical SDF `RingProgress` inheriting `currentColor`
- [x] Native `SelectableText` with double/triple-click and `Ctrl+C`
- [ ] Optional theme snapshot regression harness

```rust
use gds::ui::{Progress, RingProgress, ProgressTone};

let done = Signal::stored_local(Some(72.0));
view! {
    RingProgress(value = done, tone = ProgressTone::Success) { {"72%"} }
}
```

| Component | Layer | Native Selection |
| :--- | :---: | ---: |
| `SelectableText` | Layer 0 · Primitives | Yes |
| `MarkdownView` | Layer 2 · Controls | Yes |
| `LoadingOverlay` | Layer 5 · Feedback | Scrim |
"#;

pub fn render_progress_and_ring(ctx: StoryCtx) -> AnyView {
    let pct = RwSignal::new_local(68.0_f64);
    let indeterminate = RwSignal::new_local(false);
    let current = Signal::derive_local(move || (!indeterminate.get()).then(|| pct.get()));

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Linear Progress (Determinate, Indeterminate & Semantic Tones)",
                "Wraps zgui_ui::Progress with GDS tones, size tiers, and tabular percentage readouts.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        row(class = "cb-row") {
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Sm,
                                on:click = move |_| {
                                    indeterminate.set(false);
                                    pct.update(|v| *v = (*v - 15.0).clamp(0.0, 100.0));
                                    ctx.log(format!("Progress → {:.0}%", pct.get_untracked()));
                                },
                            ) { {"−15%"} }
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Sm,
                                on:click = move |_| {
                                    indeterminate.set(false);
                                    pct.update(|v| *v = (*v + 15.0).clamp(0.0, 100.0));
                                    ctx.log(format!("Progress → {:.0}%", pct.get_untracked()));
                                },
                            ) { {"+15%"} }
                            Button(
                                variant = ButtonVariant::Ghost,
                                size = ButtonSize::Sm,
                                on:click = move |_| {
                                    indeterminate.update(|m| *m = !*m);
                                    ctx.log(format!("Progress indeterminate = {}", indeterminate.get_untracked()));
                                },
                            ) {
                                {move || if indeterminate.get() { "Switch to Determinate" } else { "Toggle Indeterminate" }}
                            }
                        }
                        Progress(
                            value = current,
                            label = Signal::stored_local("CalDAV Incremental Sync".to_owned()),
                            show_value = true,
                            size = ProgressSize::Md,
                        )
                        Progress(
                            value = Signal::stored_local(Some(92.0)),
                            tone = Signal::stored_local(ProgressTone::Success),
                            label = Signal::stored_local("Local Cache Verification".to_owned()),
                            show_value = true,
                            size = ProgressSize::Sm,
                        )
                        Progress(
                            value = Signal::stored_local(Some(78.0)),
                            tone = Signal::stored_local(ProgressTone::Warning),
                            label = Signal::stored_local("Attachment Quota".to_owned()),
                            show_value = true,
                            size = ProgressSize::Xs,
                        )
                        Progress(
                            value = Signal::stored_local(None::<f64>),
                            tone = Signal::stored_local(ProgressTone::Primary),
                            label = Signal::stored_local("Indexing messages…".to_owned()),
                        )
                    }
                }),
            )}
            {story_card(
                "RingProgress (Analytical SDF Coverage Shader)",
                "Crisp GPU circular progress inheriting currentColor across tones, sizes, and indeterminate spinner fallback.",
                AnyView::new(view! {
                    row(class = "cb-row") {
                        RingProgress(value = current, size = 56.0, stroke_width = 5.0) {
                            {move || if indeterminate.get() { "…".to_owned() } else { format!("{:.0}%", pct.get()) }}
                        }
                        RingProgress(
                            value = Signal::stored_local(Some(100.0)),
                            tone = Signal::stored_local(ProgressTone::Success),
                            size = 56.0,
                            stroke_width = 5.0,
                        ) { {"100%"} }
                        RingProgress(
                            value = Signal::stored_local(Some(64.0)),
                            tone = Signal::stored_local(ProgressTone::Warning),
                            size = 56.0,
                            stroke_width = 5.0,
                        ) { {"64%"} }
                        RingProgress(
                            value = Signal::stored_local(Some(28.0)),
                            tone = Signal::stored_local(ProgressTone::Danger),
                            size = 56.0,
                            stroke_width = 5.0,
                        ) { {"28%"} }
                        RingProgress(
                            value = Signal::stored_local(None::<f64>),
                            tone = Signal::stored_local(ProgressTone::Primary),
                            size = 44.0,
                            label = Signal::stored_local("Syncing".to_owned()),
                        )
                    }
                }),
            )}
        }
    })
}

pub fn render_skeleton_and_overlay(ctx: StoryCtx) -> AnyView {
    let skeleton_loading = RwSignal::new_local(true);
    let overlay_busy = RwSignal::new_local(true);

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Skeleton & SkeletonText Placeholders",
                "Calm neutral-pulse placeholders for async cards, avatars, and multi-line summaries.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        row(class = "cb-row") {
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Sm,
                                on:click = move |_| {
                                    skeleton_loading.update(|v| *v = !*v);
                                    ctx.log(format!("Skeleton loading = {}", skeleton_loading.get_untracked()));
                                },
                            ) {
                                {move || if skeleton_loading.get() { "Show Loaded Content" } else { "Show Skeleton" }}
                            }
                        }
                        {move || {
                            if skeleton_loading.get() {
                                AnyView::new(view! {
                                    Card {
                                        CardContent {
                                            row(class = "cb-row") {
                                                Skeleton(variant = SkeletonVariant::Circle, width = "40px", height = "40px")
                                                column(class = "cb-col") {
                                                    Skeleton(variant = SkeletonVariant::Text, width = "160px")
                                                    Skeleton(variant = SkeletonVariant::Text, width = "110px")
                                                }
                                            }
                                            SkeletonText(lines = 3)
                                            Skeleton(variant = SkeletonVariant::Rect, height = "72px")
                                        }
                                    }
                                })
                            } else {
                                AnyView::new(view! {
                                    Card {
                                        CardHeader {
                                            CardTitle { {"Sync Summary Ready"} }
                                            CardDescription { {"3 accounts synced · 0 conflicts detected"} }
                                        }
                                        CardContent {
                                            row(class = "cb-row") {
                                                Tag(tone = TagTone::Success, size = TagSize::Sm) { {"Up to date"} }
                                                SelectableText(muted = true) {
                                                    {"All remote calendars and mailboxes are hydrated in local storage."}
                                                }
                                            }
                                        }
                                    }
                                })
                            }
                        }}
                    }
                }),
            )}
            {story_card(
                "LoadingOverlay (Scoped Region Scrim)",
                "Locks a local panel or form with a blurred translucent scrim, Spinner, and a11y busy state.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        row(class = "cb-row") {
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Sm,
                                icon = IconName::RefreshCw,
                                on:click = move |_| {
                                    overlay_busy.update(|b| *b = !*b);
                                    ctx.log(format!("LoadingOverlay visible = {}", overlay_busy.get_untracked()));
                                },
                            ) {
                                {move || if overlay_busy.get() { "Hide LoadingOverlay" } else { "Show LoadingOverlay" }}
                            }
                        }
                        LoadingOverlay(
                            visible = Signal::derive_local(move || overlay_busy.get()),
                            label = Signal::stored_local("Verifying CalDAV credentials…".to_owned()),
                        ) {
                            Card {
                                CardHeader {
                                    CardTitle { {"Remote Account Settings"} }
                                    CardDescription { {"Controls underneath are non-interactive while LoadingOverlay is active."} }
                                }
                                CardContent {
                                    row(class = "cb-row") {
                                        Button(variant = ButtonVariant::Default, size = ButtonSize::Sm) { {"Save Account"} }
                                        Button(variant = ButtonVariant::Outline, size = ButtonSize::Sm) { {"Test Connection"} }
                                    }
                                }
                            }
                        }
                    }
                }),
            )}
        }
    })
}

pub fn render_selectable_and_markdown(ctx: StoryCtx) -> AnyView {
    let md_source = RwSignal::new_local(SAMPLE_MARKDOWN.to_owned());
    let md_bind = Binding::controlled(
        Signal::derive_local(move || md_source.get()),
        move |next: String| md_source.set(next),
    );

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "SelectableText (Native Pointer Selection + Ctrl+C)",
                "Drag across any phrase, double-click a word, or triple-click a paragraph to copy read-only text.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        SelectableText {
                            {"Drag to select this meeting note, double-click any identifier, and press Ctrl+C to copy it to the Wayland clipboard."}
                        }
                        SelectableText(mono = true, muted = true) {
                            {"UID: 7f4a2c9e-8b1d-4e3a-9c5b-20261222@gandesktop.org · ETag: \"v14-sync-9a8c\""}
                        }
                    }
                }),
            )}
            {story_card(
                "MarkdownView (GFM + Live Preview)",
                "Spec-compliant GitHub-Flavored Markdown with copyable code blocks, task lists, tables, and safe links.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        MarkdownView(
                            source = Signal::derive_local(move || md_source.get()),
                            on_link = UnsyncCallback::new(move |url: String| {
                                ctx.log(format!("Markdown link clicked → {url}"));
                            }),
                        )
                        TextareaField(
                            value = md_bind,
                            label = "Edit live Markdown source".to_owned(),
                            placeholder = "Type Markdown…".to_owned(),
                        )
                    }
                }),
            )}
        }
    })
}
