//! Layer 0 Primitives stories: Badge/Tag, EmptyState, Kbd/Separator, Spinner/CapacityBar, Icons.

use gds::ui::{
    AvatarBadgeProps, AvatarGroupCountProps, AvatarGroupProps, AvatarProps, AvatarSize, BadgeProps,
    BadgeVariant, CapacityBarProps, CapacityTone, CardActionProps, CardContentProps,
    CardDescriptionProps, CardFooterProps, CardHeaderProps, CardProps, CardTitleProps,
    EmptyStateProps, GroupBoxProps, IconName, IconProps, KbdGroupProps, KbdProps, LinkProps,
    LinkTone, SeparatorOrientation, SeparatorProps, SpinnerProps, TagProps, TagSize, TagTone,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::InputFieldProps,
    notifications,
};
use zgui::{
    platform::{ClipboardKind, ClipboardMime},
    prelude::*,
    reactive::UnsyncCallback,
    view,
    vocab::Role,
};
use zgui_ui_primitives::Binding;

use crate::stories::{StoryCtx, story_card};

pub fn render_avatar_and_group(_ctx: StoryCtx) -> AnyView {
    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Avatar Sizes & Monogram Initials",
                "Automatically computes two-letter Latin or single CJK initials from `label` when no image `src` is provided.",
                AnyView::new(view! {
                    row(class = "cb-row") {
                        Avatar(size = AvatarSize::Sm, label = "Clara Lindqvist".to_owned())
                        Avatar(size = AvatarSize::Md, label = "Atlas Chen".to_owned()) {
                            text { {"AC"} }
                            AvatarBadge(class = "cb-avatar-status--online", label = "Online".to_owned())
                        }
                        Avatar(size = AvatarSize::Lg, label = "林晓明".to_owned()) {
                            text { {"林"} }
                            AvatarBadge(class = "cb-avatar-status--busy", label = "In meeting".to_owned())
                        }
                        Avatar(size = AvatarSize::Lg, fallback = "GD".to_owned())
                    }
                }),
            )}
            {story_card(
                "AvatarGroup & Overflow Counter",
                "Overlapping attendee stack with `+N` overflow badge for meeting headers and shared calendars.",
                AnyView::new(view! {
                    row(class = "cb-row") {
                        AvatarGroup(size = AvatarSize::Md) {
                            Avatar(size = AvatarSize::Md, label = "Clara Lindqvist".to_owned())
                            Avatar(size = AvatarSize::Md, label = "Devon Park".to_owned())
                            Avatar(size = AvatarSize::Md, label = "Yuki Sato".to_owned())
                            Avatar(size = AvatarSize::Md, label = "林晓明".to_owned())
                            AvatarGroupCount { {"+4"} }
                        }
                        AvatarGroup(size = AvatarSize::Sm) {
                            Avatar(size = AvatarSize::Sm, label = "Alice".to_owned())
                            Avatar(size = AvatarSize::Sm, label = "Bob".to_owned())
                            AvatarGroupCount { {"+2"} }
                        }
                    }
                }),
            )}
        }
    })
}

pub fn render_card_and_group_box(ctx: StoryCtx) -> AnyView {
    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Card (Composable Header, Action, Content & Footer)",
                "Calm GDS surface card mirroring shadcn/ui Card and GPUI Kit panels.",
                AnyView::new(view! {
                    row(class = "cb-card-grid") {
                        box(class = "cb-card-slot") {
                            Card {
                                CardHeader {
                                    CardTitle { {"CalDAV Sync Account"} }
                                    CardDescription { {"Nextcloud · RFC 4791 + RFC 6578 incremental sync"} }
                                    CardAction {
                                        Tag(tone = TagTone::Success, size = TagSize::Xs) { {"Connected"} }
                                    }
                                }
                                CardContent {
                                    text(class = "cb-card__desc") {
                                        {"Last synced 2 minutes ago across 4 collections with zero ETag conflicts."}
                                    }
                                }
                                CardFooter {
                                    Button(
                                        variant = ButtonVariant::Outline,
                                        size = ButtonSize::Xs,
                                        icon = IconName::RefreshCw,
                                        on:click = move |_| {
                                            ctx.log("Card action → Sync Now");
                                            notifications::info("Triggered CalDAV sync");
                                        },
                                    ) { {"Sync Now"} }
                                }
                            }
                        }
                        box(class = "cb-card-slot") {
                            Card(compact = true) {
                                CardHeader {
                                    CardTitle { {"Compact Card"} }
                                    CardDescription { {"Tighter padding for sidebars & inspectors"} }
                                }
                                CardContent {
                                    text(class = "cb-card__desc") {
                                        {"Ideal for summary callouts and quick inspection panels."}
                                    }
                                }
                            }
                        }
                    }
                }),
            )}
            {story_card(
                "GroupBox (GPUI Kit Desktop Section Frame)",
                "Subtle filled or outline titled group containers for forms, settings, and inspector sections.",
                AnyView::new(view! {
                    row(class = "cb-card-grid") {
                        box(class = "cb-card-slot") {
                            GroupBox(
                                title = Signal::stored_local("Schedule Window".to_owned()),
                                trailing = AnyView::new(view! {
                                    Tag(size = TagSize::Xs) { {"UTC+8"} }
                                }),
                            ) {
                                text(class = "cb-card__desc") {
                                    {"Default filled surface GroupBox used to group related fields."}
                                }
                            }
                        }
                        box(class = "cb-card-slot") {
                            GroupBox(
                                title = Signal::stored_local("Storage Diagnostics".to_owned()),
                                outline = true,
                            ) {
                                text(class = "cb-card__desc") {
                                    {"Outline variant for nested panels inside cards or dialogs."}
                                }
                            }
                        }
                    }
                }),
            )}
        }
    })
}

pub fn render_link(ctx: StoryCtx) -> AnyView {
    AnyView::new(view! {
        {story_card(
            "Link Tones, External Indicator & Keyboard Activation",
            "Focus with Tab and press Enter/Space or click; emits `on_open` with the target `href`.",
            AnyView::new(view! {
                column(class = "cb-col") {
                    row(class = "cb-row") {
                        Link(
                            href = Signal::stored_local("https://gandesktop.org/docs".to_owned()),
                            external = true,
                            on_open = UnsyncCallback::new(move |url: String| {
                                ctx.log(format!("Opened Link → {url}"));
                                notifications::info(format!("Opening {url}"));
                            }),
                        ) { {"GDS Architecture Docs"} }
                        Link(
                            href = Signal::stored_local("https://meet.example.org/gds-weekly".to_owned()),
                            tone = LinkTone::Muted,
                            external = true,
                            on_open = UnsyncCallback::new(move |url: String| {
                                ctx.log(format!("Opened Muted Link → {url}"));
                            }),
                        ) { {"Join Video Conference"} }
                        Link(
                            tone = LinkTone::Danger,
                            on_open = UnsyncCallback::new(move |_| {
                                ctx.log("Clicked Danger Link");
                            }),
                        ) { {"Revoke OAuth Session"} }
                        Link(
                            disabled = Signal::stored_local(true),
                            on_open = UnsyncCallback::new(move |_| {
                                ctx.log("Should not fire");
                            }),
                        ) { {"Disabled Link"} }
                    }
                }
            }),
        )}
    })
}

pub fn render_badge_and_tag(ctx: StoryCtx) -> AnyView {
    let unread = RwSignal::new_local(7usize);
    let tags = RwSignal::new_local(vec![
        "Wayland".to_owned(),
        "Vello".to_owned(),
        "RFC 5545".to_owned(),
        "Stylo CSS".to_owned(),
    ]);

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Badge Variants",
                "Count (capped at max), status dot, and icon badges anchored to a host surface.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        row(class = "cb-row") {
                            Badge(count = Signal::derive_local(move || unread.get())) {
                                box(class = "cb-badge-demo-box") {
                                    Icon(name = IconName::Bell, size = 16.0)
                                }
                            }
                            Badge(count = Signal::stored_local(142), max = 99) {
                                box(class = "cb-badge-demo-box") {
                                    Icon(name = IconName::MessageSquare, size = 16.0)
                                }
                            }
                            Badge(variant = BadgeVariant::Dot) {
                                box(class = "cb-badge-demo-box") {
                                    Icon(name = IconName::Calendar, size = 16.0)
                                }
                            }
                            Badge(variant = BadgeVariant::Icon(IconName::Check)) {
                                box(class = "cb-badge-demo-box") {
                                    Icon(name = IconName::User, size = 16.0)
                                }
                            }
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Xs,
                                icon = IconName::Plus,
                                on:click = move |_| {
                                    unread.update(|n| *n += 1);
                                    ctx.log(format!("Badge count → {}", unread.get_untracked()));
                                },
                            ) { {"Increment"} }
                            Button(
                                variant = ButtonVariant::Ghost,
                                size = ButtonSize::Xs,
                                on:click = move |_| {
                                    unread.set(0);
                                    ctx.log("Badge count cleared");
                                },
                            ) { {"Clear"} }
                        }
                    }
                }),
            )}
            {story_card(
                "Semantic Tags & Closable Chips",
                "Soft, outline, pill, dot-colored, and removable Tag pills across all semantic tones.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        row(class = "cb-row") {
                            Tag(tone = TagTone::Default) { {"Default"} }
                            Tag(tone = TagTone::Primary) { {"Primary"} }
                            Tag(tone = TagTone::Secondary) { {"Secondary"} }
                            Tag(tone = TagTone::Success, icon = IconName::Check) { {"Accepted"} }
                            Tag(tone = TagTone::Warning, icon = IconName::TriangleAlert) { {"Tentative"} }
                            Tag(tone = TagTone::Danger) { {"Overdue"} }
                        }
                        row(class = "cb-row") {
                            Tag(tone = TagTone::Primary, outline = true) { {"Outline"} }
                            Tag(tone = TagTone::Success, outline = true, pill = true) { {"Pill"} }
                            Tag(size = TagSize::Xs, tabular = true) { {"14:30"} }
                            Tag(
                                size = TagSize::Md,
                                dot_color = Signal::stored_local(Some("var(--gds-primary)".to_owned())),
                            ) { {"Work Calendar"} }
                        }
                        row(class = "cb-row") {
                            {move || {
                                tags.get()
                                    .into_iter()
                                    .enumerate()
                                    .map(|(idx, label)| {
                                        let removed = label.clone();
                                        AnyView::new(view! {
                                            Tag(
                                                tone = TagTone::Secondary,
                                                closable = true,
                                                on_close = UnsyncCallback::new(move |()| {
                                                    tags.update(|list| {
                                                        if idx < list.len() {
                                                            list.remove(idx);
                                                        }
                                                    });
                                                    ctx.log(format!("Removed tag \"{removed}\""));
                                                }),
                                            ) { {label} }
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            }}
                            Button(
                                variant = ButtonVariant::Ghost,
                                size = ButtonSize::Xs,
                                icon = IconName::RotateCcw,
                                on:click = move |_| {
                                    tags.set(vec![
                                        "Wayland".to_owned(),
                                        "Vello".to_owned(),
                                        "RFC 5545".to_owned(),
                                        "Stylo CSS".to_owned(),
                                    ]);
                                    ctx.log("Restored removable tags");
                                },
                            ) { {"Reset"} }
                        }
                    }
                }),
            )}
        }
    })
}

pub fn render_empty_state(ctx: StoryCtx) -> AnyView {
    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Standard & Actionable EmptyState",
                "Centered placeholder with icon media, title, description, and primary CTA button.",
                AnyView::new(view! {
                    EmptyState(
                        icon = IconName::Calendar,
                        icon_size = 32.0,
                        title = Signal::stored_local("No upcoming events".to_owned()),
                        description = Signal::stored_local(
                            "Your next three weeks are clear. Create an event or subscribe to a calendar feed."
                                .to_owned(),
                        ),
                        bordered = true,
                        action = AnyView::new(view! {
                            Button(
                                variant = ButtonVariant::Default,
                                size = ButtonSize::Sm,
                                icon = IconName::Plus,
                                on:click = move |_| {
                                    ctx.log("EmptyState CTA clicked");
                                    notifications::info("Created demo event from EmptyState");
                                },
                            ) { {"New Event"} }
                        }),
                    )
                }),
            )}
            {story_card(
                "Compact Sidebar / Panel EmptyState",
                "Dense footprint suited for inspector panes, popovers, and command palettes.",
                AnyView::new(view! {
                    EmptyState(
                        icon = IconName::CircleCheck,
                        description = Signal::stored_local("All tasks completed for today.".to_owned()),
                        compact = true,
                        bordered = true,
                    )
                }),
            )}
        }
    })
}

pub fn render_kbd_and_separator(_ctx: StoryCtx) -> AnyView {
    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Kbd & KbdGroup",
                "Shortcut keycaps rendered with GDS hairline borders and tabular typography.",
                AnyView::new(view! {
                    row(class = "cb-row") {
                        Kbd { {"Esc"} }
                        Kbd { {"Enter"} }
                        KbdGroup {
                            Kbd { {"Ctrl"} }
                            Kbd { {"K"} }
                        }
                        KbdGroup {
                            Kbd { {"Ctrl"} }
                            Kbd { {"Shift"} }
                            Kbd { {"P"} }
                        }
                        KbdGroup {
                            Kbd { {"Alt"} }
                            Kbd { {"←"} }
                        }
                    }
                }),
            )}
            {story_card(
                "Separator (Horizontal, Labeled, Vertical)",
                "Semantic 1px hairline dividers with optional centered label or vertical split.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        Separator()
                        Separator(label = Signal::stored_local("OR CONTINUE WITH".to_owned()))
                        row(class = "cb-vsep-row") {
                            text { {"Week"} }
                            Separator(orientation = SeparatorOrientation::Vertical)
                            text { {"Month"} }
                            Separator(orientation = SeparatorOrientation::Vertical)
                            text { {"Agenda"} }
                        }
                    }
                }),
            )}
        }
    })
}

pub fn render_spinner_and_capacity(ctx: StoryCtx) -> AnyView {
    let usage = RwSignal::new_local(0.62_f32);

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Spinner",
                "Analytical WGSL SDF spinner across standard icon scales.",
                AnyView::new(view! {
                    row(class = "cb-row") {
                        Spinner(size = 14.0)
                        Spinner(size = 18.0)
                        Spinner(size = 24.0)
                        Spinner(size = 32.0)
                    }
                }),
            )}
            {story_card(
                "CapacityBar (Determinate, Auto Thresholds & Indeterminate)",
                "4px borderless meter with automatic Warning (>=85%) and Danger (>=95%) tones.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        CapacityBar(
                            label = Signal::derive_local(move || {
                                format!("{:.0}% used (Auto tone)", usage.get() * 100.0)
                            }),
                            fraction = Signal::derive_local(move || Some(usage.get())),
                            tone = Signal::stored_local(CapacityTone::Auto),
                        )
                        row(class = "cb-row") {
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Xs,
                                on:click = move |_| {
                                    usage.set(0.45);
                                    ctx.log("Capacity → 45% (Normal)");
                                },
                            ) { {"45%"} }
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Xs,
                                on:click = move |_| {
                                    usage.set(0.88);
                                    ctx.log("Capacity → 88% (Warning)");
                                },
                            ) { {"88%"} }
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Xs,
                                on:click = move |_| {
                                    usage.set(0.97);
                                    ctx.log("Capacity → 97% (Danger)");
                                },
                            ) { {"97%"} }
                        }
                        Separator()
                        CapacityBar(
                            label = Signal::stored_local("Indexing mail archive… (indeterminate)".to_owned()),
                            fraction = Signal::stored_local(None),
                        )
                    }
                }),
            )}
        }
    })
}

pub fn render_icons(ctx: StoryCtx) -> AnyView {
    let filter = RwSignal::new_local(String::new());
    let filter_bind = Binding::controlled(
        Signal::derive_local(move || filter.get()),
        move |v: String| filter.set(v),
    );

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Embedded Vector Icon Catalog",
                "All bundled Lucide & Tabler icons (`IconName::ALL`). Click any tile to copy its identifier.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        row(class = "cb-row") {
                            box(class = "cb-field-cell") {
                                InputField(
                                    value = filter_bind,
                                    compact = true,
                                    clearable = true,
                                    leading_icon = IconName::Search,
                                    placeholder = Signal::stored_local("Filter icons (e.g. calendar, arrow, file)…".to_owned()),
                                    label = Signal::stored_local("Filter icons".to_owned()),
                                    on_clear = UnsyncCallback::new(move |()| filter.set(String::new())),
                                )
                            }
                            box(class = "cb-readout") {
                                {move || {
                                    let q = filter.get().trim().to_ascii_lowercase();
                                    let count = IconName::ALL
                                        .iter()
                                        .filter(|ic| q.is_empty() || ic.as_str().contains(&q))
                                        .count();
                                    format!("{count} / {} icons", IconName::ALL.len())
                                }}
                            }
                        }
                        row(class = "cb-icon-grid") {
                            {move || {
                                let q = filter.get().trim().to_ascii_lowercase();
                                let matched: Vec<IconName> = IconName::ALL
                                    .iter()
                                    .copied()
                                    .filter(|ic| q.is_empty() || ic.as_str().contains(&q))
                                    .collect();
                                if matched.is_empty() {
                                    return vec![AnyView::new(view! {
                                        EmptyState(
                                            icon = IconName::Search,
                                            description = Signal::stored_local("No matching icons.".to_owned()),
                                            compact = true,
                                        )
                                    })];
                                }
                                matched
                                    .into_iter()
                                    .map(|ic| {
                                        let name = ic.as_str();
                                        let copy_text = format!("IconName::{ic:?}");
                                        let a11y_name = copy_text.clone();
                                        AnyView::new(view! {
                                            column(
                                                class = "cb-icon-tile",
                                                a11y:role = Role::Button,
                                                a11y:label = a11y_name,
                                                on:click = move |_| {
                                                    if let Some(clip) = try_use_clipboard() {
                                                        let bytes = copy_text.clone().into_bytes();
                                                        zgui::reactive::spawn_local(async move {
                                                            let entry = ClipboardMime::new("text/plain", bytes);
                                                            let _ = clip
                                                                .write_mime(ClipboardKind::Standard, vec![entry], None)
                                                                .await;
                                                        });
                                                    }
                                                    ctx.log(format!("Copied {copy_text}"));
                                                    notifications::info(format!("Copied {copy_text}"));
                                                },
                                            ) {
                                                Icon(name = ic, size = 18.0)
                                                text(class = "cb-icon-name") { {name} }
                                            }
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            }}
                        }
                    }
                }),
            )}
        }
    })
}
