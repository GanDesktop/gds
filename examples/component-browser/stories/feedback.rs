//! Layer 5 Feedback stories: CommandPalette, ModalDialog/ConfirmDialog, InlineBanner/Toasts, FooterStatusPopover.

use gds::ui::{
    AlertDialogProps, AlertTone, BannerTone, DescriptionListProps, DescriptionRowProps,
    FooterStatusPopoverProps, FooterStatusTone, IconName, InlineBannerProps, KbdGroupProps,
    KbdProps, SheetProps, SheetSide, SheetSize, TagProps, TagSize, TagTone,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{
        ConfirmDialogProps, DialogActionsProps, DialogDecision, DialogDescriptionProps,
        DialogFooterProps, DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps,
    },
    field::InputFieldProps,
    notifications,
};
use zgui::{prelude::*, reactive::UnsyncCallback, view};
use zgui_ui_primitives::Binding;

use crate::stories::{StoryCtx, story_card};

pub fn render_alert_dialog(ctx: StoryCtx) -> AnyView {
    let warn_open = RwSignal::new_local(false);
    let danger_open = RwSignal::new_local(false);

    let warn_bind = Binding::controlled(
        Signal::derive_local(move || warn_open.get()),
        move |v: bool| warn_open.set(v),
    );
    let danger_bind = Binding::controlled(
        Signal::derive_local(move || danger_open.get()),
        move |v: bool| danger_open.set(v),
    );

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "AlertDialog (Non-Outside-Dismissible High-Attention Confirm)",
                "Clicking the backdrop never dismisses an AlertDialog; the user must explicitly choose Cancel or Confirm.",
                AnyView::new(view! {
                    row(class = "cb-row") {
                        Button(
                            variant = ButtonVariant::Outline,
                            icon = IconName::TriangleAlert,
                            on:click = move |_| {
                                warn_open.set(true);
                                ctx.log("Opened Warning AlertDialog");
                            },
                        ) { {"Open Warning Alert"} }
                        Button(
                            variant = ButtonVariant::Destructive,
                            icon = IconName::Trash,
                            on:click = move |_| {
                                danger_open.set(true);
                                ctx.log("Opened Destructive AlertDialog");
                            },
                        ) { {"Open Destructive Alert"} }
                    }
                }),
            )}
            AlertDialog(
                open = warn_bind,
                tone = AlertTone::Warning,
                title = Signal::stored_local("Disconnect CalDAV account?".to_owned()),
                description = Signal::stored_local(
                    "Background sync will pause immediately. Existing local `.ics` snapshots stay readable."
                        .to_owned(),
                ),
                confirm_label = Signal::stored_local("Disconnect".to_owned()),
                on_confirm = UnsyncCallback::new(move |()| {
                    ctx.log("Warning AlertDialog → Confirmed");
                    notifications::warning("Disconnected demo account");
                }),
                on_cancel = UnsyncCallback::new(move |()| {
                    ctx.log("Warning AlertDialog → Cancelled");
                }),
            )
            AlertDialog(
                open = danger_bind,
                tone = AlertTone::Destructive,
                title = Signal::stored_local("Permanently purge local cache?".to_owned()),
                description = Signal::stored_local(
                    "This action removes 128 cached events and cannot be undone."
                        .to_owned(),
                ),
                confirm_label = Signal::stored_local("Purge Cache".to_owned()),
                on_confirm = UnsyncCallback::new(move |()| {
                    ctx.log("Destructive AlertDialog → Purged");
                    notifications::error("Purged demo cache");
                }),
                on_cancel = UnsyncCallback::new(move |()| {
                    ctx.log("Destructive AlertDialog → Cancelled");
                }),
            )
        }
    })
}

pub fn render_sheet(ctx: StoryCtx) -> AnyView {
    let open = RwSignal::new_local(false);
    let side = RwSignal::new_local(SheetSide::Right);
    let size = RwSignal::new_local(SheetSize::Md);

    let open_bind =
        Binding::controlled(Signal::derive_local(move || open.get()), move |v: bool| {
            open.set(v)
        });

    let launch = move |next_side: SheetSide, next_size: SheetSize, desc: &'static str| {
        side.set(next_side);
        size.set(next_size);
        open.set(true);
        ctx.log(format!("Opened Sheet ({desc})"));
    };

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Sheet (Right, Left & Bottom Slide-Over Drawers)",
                "Edge-anchored overlay with focus trap, Escape/scrim dismissal, scrollable body, and reopenable footer.",
                AnyView::new(view! {
                    row(class = "cb-row") {
                        Button(
                            variant = ButtonVariant::Default,
                            icon = IconName::PanelRight,
                            on:click = move |_| launch(SheetSide::Right, SheetSize::Md, "Right · Md"),
                        ) { {"Right Sheet (Md)"} }
                        Button(
                            variant = ButtonVariant::Outline,
                            icon = IconName::PanelRight,
                            on:click = move |_| launch(SheetSide::Right, SheetSize::Sm, "Right · Sm"),
                        ) { {"Compact Inspector (Sm)"} }
                        Button(
                            variant = ButtonVariant::Outline,
                            on:click = move |_| launch(SheetSide::Left, SheetSize::Sm, "Left · Sm"),
                        ) { {"Left Drawer"} }
                        Button(
                            variant = ButtonVariant::Outline,
                            on:click = move |_| launch(SheetSide::Bottom, SheetSize::Md, "Bottom · Md"),
                        ) { {"Bottom Sheet"} }
                    }
                }),
            )}
            {move || {
                let s = side.get();
                let sz = size.get();
                AnyView::new(view! {
                    Sheet(
                        open = open_bind,
                        side = s,
                        size = sz,
                        title = Signal::stored_local("Event Inspector Sheet".to_owned()),
                        description = Signal::stored_local(
                            "Press Escape or click outside to close; reopen any edge to verify footer reuse."
                                .to_owned(),
                        ),
                        footer = move || AnyView::new(view! {
                            row(class = "cb-row") {
                                Button(
                                    variant = ButtonVariant::Outline,
                                    size = ButtonSize::Sm,
                                    on:click = move |_| {
                                        open.set(false);
                                        ctx.log("Closed Sheet via footer Cancel");
                                    },
                                ) { {"Cancel"} }
                                Button(
                                    variant = ButtonVariant::Default,
                                    size = ButtonSize::Sm,
                                    icon = IconName::Check,
                                    on:click = move |_| {
                                        open.set(false);
                                        ctx.log("Saved Sheet changes");
                                        notifications::info("Saved drawer changes");
                                    },
                                ) { {"Apply Changes"} }
                            }
                        }),
                    ) {
                        column(class = "cb-col") {
                            DescriptionList(bordered = true) {
                                DescriptionRow(label = "Calendar", icon = IconName::Calendar) {
                                    Tag(tone = TagTone::Primary, size = TagSize::Xs) { {"Work"} }
                                }
                                DescriptionRow(label = "Schedule", icon = IconName::Clock) {
                                    {"Thu, Dec 24 · 14:00 – 15:00"}
                                }
                                DescriptionRow(label = "Location", icon = IconName::Globe) {
                                    {"Conference Room 4B"}
                                }
                            }
                            text(class = "cb-card__desc") {
                                {"Sheet wraps `zgui_ui::Sheet` with GDS typography, hairline borders, and transient overlay registration."}
                            }
                        }
                    }
                })
            }}
        }
    })
}

pub fn render_command_palette(ctx: StoryCtx) -> AnyView {
    AnyView::new(view! {
        {story_card(
            "CommandPalette (Spotlight Ctrl+K)",
            "Modal command palette combining InputField, Up/Down/Home/End keyboard navigation, category Tags, and EmptyState.",
            AnyView::new(view! {
                column(class = "cb-col") {
                    row(class = "cb-row") {
                        Button(
                            variant = ButtonVariant::Default,
                            icon = IconName::Search,
                            on:click = move |_| ctx.open_palette(),
                        ) { {"Open Component Command Palette"} }
                        KbdGroup {
                            Kbd { {"Ctrl"} }
                            Kbd { {"K"} }
                        }
                    }
                    text(class = "cb-card__desc") {
                        {"Tip: Press Ctrl+K from anywhere in this browser to jump directly to any component story."}
                    }
                }
            }),
        )}
    })
}

pub fn render_modal_and_confirm(ctx: StoryCtx) -> AnyView {
    let modal_open = RwSignal::new_local(false);
    let modal_gen = RwSignal::new_local(0_u64);
    let confirm_open = RwSignal::new_local(false);
    let confirm_gen = RwSignal::new_local(0_u64);
    let draft_name = RwSignal::new_local("Design System Sync".to_owned());

    let name_bind = Binding::controlled(
        Signal::derive_local(move || draft_name.get()),
        move |v: String| draft_name.set(v),
    );
    let confirm_bind = Binding::controlled(
        Signal::derive_local(move || confirm_open.get()),
        move |v: bool| confirm_open.set(v),
    );

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "ModalDialog & ConfirmDialog",
                "Focus-trapped modal overlays with Escape/scrim dismissal, keyboard mnemonics, and destructive confirmation.",
                AnyView::new(view! {
                    row(class = "cb-row") {
                        Button(
                            variant = ButtonVariant::Default,
                            icon = IconName::Plus,
                            on:click = move |_| {
                                modal_gen.update(|g| *g += 1);
                                modal_open.set(true);
                                ctx.log("Opened ModalDialog");
                            },
                        ) { {"Open Form Modal"} }
                        Button(
                            variant = ButtonVariant::Destructive,
                            icon = IconName::Trash,
                            on:click = move |_| {
                                confirm_gen.update(|g| *g += 1);
                                confirm_open.set(true);
                                ctx.log("Opened destructive ConfirmDialog");
                            },
                        ) { {"Open Destructive Confirm"} }
                    }
                }),
            )}
            ModalDialog(
                open = modal_open,
                size = DialogSize::Sm,
                generation = modal_gen,
                on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
                    if decision == DialogDecision::Confirm {
                        let name = draft_name.get_untracked();
                        ctx.log(format!("Modal confirmed → \"{name}\""));
                        notifications::info(format!("Saved \"{name}\""));
                    } else {
                        ctx.log("Modal cancelled");
                    }
                }),
            ) {
                DialogHeader {
                    DialogTitle { {"Create Workspace Profile"} }
                    DialogDescription { {"Demonstrates ModalDialog header, form body, and DialogActions footer."} }
                }
                column(class = "cb-field-cell") {
                    text(class = "cb-field-label") { {"Profile Name"} }
                    InputField(
                        value = name_bind,
                        compact = true,
                        label = Signal::stored_local("Profile Name".to_owned()),
                    )
                }
                DialogFooter {
                    DialogActions(
                        primary_label = Signal::stored_local("Save".to_owned()),
                        cancel_label = Signal::stored_local("Cancel".to_owned()),
                    )
                }
            }
            ConfirmDialog(
                open = confirm_bind,
                generation = Signal::derive_local(move || confirm_gen.get()),
                title = Signal::stored_local("Delete 2 cached calendars?".to_owned()),
                description = Signal::stored_local(
                    "Local vdir snapshots will be removed. Remote CalDAV data remains unaffected.".to_owned(),
                ),
                icon = Signal::stored_local(Some(IconName::TriangleAlert)),
                items = Signal::stored_local(vec![
                    "Wayland OSS (8 events)".to_owned(),
                    "Public Holidays (4 events)".to_owned(),
                ]),
                confirm_label = Signal::stored_local("Delete".to_owned()),
                cancel_label = Signal::stored_local("Cancel".to_owned()),
                destructive = Signal::stored_local(true),
                on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
                    if decision == DialogDecision::Confirm {
                        ctx.log("ConfirmDialog → Deleted");
                        notifications::warning("Confirmed destructive action (demo)");
                    } else {
                        ctx.log("ConfirmDialog → Cancelled");
                    }
                }),
            )
        }
    })
}

pub fn render_banner_and_toasts(ctx: StoryCtx) -> AnyView {
    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "InlineBanner (All Semantic Tones)",
                "Calm flat surfaces with 3px left accent bars and optional action slots.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        InlineBanner(
                            tone = Signal::stored_local(BannerTone::Info),
                            summary = Signal::stored_local("Incremental CalDAV sync uses RFC 6578 sync-tokens.".to_owned()),
                        )
                        InlineBanner(
                            tone = Signal::stored_local(BannerTone::Success),
                            summary = Signal::stored_local("All 34 headless visual E2E assertions passed.".to_owned()),
                        )
                        InlineBanner(
                            tone = Signal::stored_local(BannerTone::Warning),
                            summary = Signal::stored_local("2 ETag conflicts detected during remote push.".to_owned()),
                            actions = AnyView::new(view! {
                                Button(
                                    variant = ButtonVariant::Outline,
                                    size = ButtonSize::Xs,
                                    on:click = move |_| {
                                        ctx.log("Clicked InlineBanner action");
                                        notifications::info("Opened conflict reviewer");
                                    },
                                ) { {"Review"} }
                            }),
                        )
                        InlineBanner(
                            tone = Signal::stored_local(BannerTone::Error),
                            summary = Signal::stored_local("Authentication token expired — sign in again to resume sync.".to_owned()),
                        )
                    }
                }),
            )}
            {story_card(
                "Live Toast Notifications",
                "Trigger non-blocking GDS toasts rendered by NotificationHost.",
                AnyView::new(view! {
                    row(class = "cb-row") {
                        Button(
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Sm,
                            icon = IconName::Info,
                            on:click = move |_| {
                                notifications::info("Synced 12 events from Work calendar");
                                ctx.log("Emitted Info toast");
                            },
                        ) { {"Info Toast"} }
                        Button(
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Sm,
                            icon = IconName::TriangleAlert,
                            on:click = move |_| {
                                notifications::warning("Remote server returned HTTP 412 Precondition Failed");
                                ctx.log("Emitted Warning toast");
                            },
                        ) { {"Warning Toast"} }
                        Button(
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Sm,
                            icon = IconName::CircleAlert,
                            on:click = move |_| {
                                notifications::error("Failed to connect to caldav.example.org");
                                ctx.log("Emitted Error toast");
                            },
                        ) { {"Error Toast"} }
                    }
                }),
            )}
        }
    })
}

pub fn render_status_popover(ctx: StoryCtx) -> AnyView {
    let open = RwSignal::new_local(false);
    let tone = RwSignal::new_local(FooterStatusTone::Active);

    let open_bind =
        Binding::controlled(Signal::derive_local(move || open.get()), move |v: bool| {
            open.set(v)
        });

    AnyView::new(view! {
        {story_card(
            "FooterStatusPopover",
            "24px footer capsule that opens an upward-anchored opaque status panel.",
            AnyView::new(view! {
                column(class = "cb-col") {
                    row(class = "cb-row") {
                        Button(
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Xs,
                            on:click = move |_| {
                                tone.set(FooterStatusTone::Idle);
                                ctx.log("Status tone → Idle");
                            },
                        ) { {"Idle"} }
                        Button(
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Xs,
                            on:click = move |_| {
                                tone.set(FooterStatusTone::Active);
                                ctx.log("Status tone → Active");
                            },
                        ) { {"Active"} }
                        Button(
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Xs,
                            on:click = move |_| {
                                tone.set(FooterStatusTone::Offline);
                                ctx.log("Status tone → Offline");
                            },
                        ) { {"Offline"} }
                        Button(
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Xs,
                            on:click = move |_| {
                                tone.set(FooterStatusTone::Attention);
                                ctx.log("Status tone → Attention");
                            },
                        ) { {"Attention"} }
                    }
                    row(class = "cb-row") {
                        FooterStatusPopover(
                            open = open_bind,
                            tone = Signal::derive_local(move || tone.get()),
                            label = Signal::derive_local(move || match tone.get() {
                                FooterStatusTone::Idle => "Up to date".to_owned(),
                                FooterStatusTone::Active => "Syncing 3 collections…".to_owned(),
                                FooterStatusTone::Offline => "Offline mode".to_owned(),
                                FooterStatusTone::Attention => "1 sync conflict".to_owned(),
                            }),
                            badge = Signal::derive_local(move || match tone.get() {
                                FooterStatusTone::Attention => Some("1".to_owned()),
                                _ => None,
                            }),
                        ) {
                            column(class = "cb-popover-pad") {
                                row(class = "cb-row") {
                                    text(class = "cb-card__title") { {"Background Sync"} }
                                    Tag(tone = TagTone::Primary, size = TagSize::Xs) { {"RFC 6578"} }
                                }
                                text(class = "cb-card__desc") {
                                    {"All local vdir writes are atomic and tracked with optimistic ETag verification."}
                                }
                            }
                        }
                    }
                }
            }),
        )}
    })
}
