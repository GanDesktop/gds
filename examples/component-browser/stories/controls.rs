//! Layer 2 Controls stories: Button/CopyButton, Tabs, Popover, TreeView, DescriptionList, Disclosure/Menus.

use std::collections::HashSet;
use std::rc::Rc;

use gds::ui::{
    AccordionContentProps, AccordionItemProps, AccordionProps, AccordionSelection,
    AccordionTriggerProps, AnchoredPopoverProps, AvatarProps, AvatarSize, CopyButtonProps,
    DescriptionLayout, DescriptionListProps, DescriptionRowProps, DescriptionSize,
    HoverCardContentProps, HoverCardProps, HoverCardTriggerProps, IconButtonProps, IconName,
    IconProps, LinkProps, OverflowAction, OverflowToolbarProps, PopoverRect, RectPopoverProps,
    TabsContentProps, TabsListProps, TabsProps, TabsSize, TabsTriggerProps, TabsVariant, TagProps,
    TagSize, TagTone, TreeItem, TreeViewProps,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    disclosure::{DisclosureIconProps, DisclosureProps},
    menu::{ContextMenuHostProps, MenuModel},
    notifications,
};
use zgui::{prelude::*, reactive::UnsyncCallback, view};
use zgui_ui_primitives::{Align, Binding, Placement, Side};

use crate::stories::{StoryCtx, story_card};

pub fn render_accordion(ctx: StoryCtx) -> AnyView {
    let single = RwSignal::new_local(vec!["sync".to_owned()]);
    let multi = RwSignal::new_local(vec!["shortcuts".to_owned(), "themes".to_owned()]);

    let single_bind = Binding::controlled(
        Signal::derive_local(move || single.get()),
        move |next: Vec<String>| {
            ctx.log(format!("Single Accordion open → {next:?}"));
            single.set(next);
        },
    );
    let multi_bind = Binding::controlled(
        Signal::derive_local(move || multi.get()),
        move |next: Vec<String>| {
            ctx.log(format!("Multiple Accordion open → {next:?}"));
            multi.set(next);
        },
    );

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Accordion (Single Collapsible)",
                "Only one section stays open at a time; keyboard arrows move between triggers.",
                AnyView::new(view! {
                    Accordion(
                        value = single_bind,
                        selection = AccordionSelection::Single,
                        collapsible = true,
                    ) {
                        AccordionItem(value = "sync") {
                            AccordionTrigger(icon = IconName::RefreshCw) { {"CalDAV Incremental Sync"} }
                            AccordionContent {
                                text(class = "cb-card__desc") {
                                    {"Uses RFC 6578 sync-collection tokens with ETag conflict detection and atomic vdir persistence."}
                                }
                            }
                        }
                        AccordionItem(value = "offline") {
                            AccordionTrigger(icon = IconName::HardDrive) { {"Local-First Storage"} }
                            AccordionContent {
                                text(class = "cb-card__desc") {
                                    {"Every event is stored as standard RFC 5545 `.ics` files in XDG data directories."}
                                }
                            }
                        }
                        AccordionItem(value = "disabled-item", disabled = Signal::stored_local(true)) {
                            AccordionTrigger(icon = IconName::Lock) { {"Enterprise Policy (Locked)"} }
                            AccordionContent {
                                text(class = "cb-card__desc") { {"Managed by administrator."} }
                            }
                        }
                    }
                }),
            )}
            {story_card(
                "Accordion (Multiple Open Simultaneously)",
                "Independent collapsible panels suited for inspector metadata and filter sidebars.",
                AnyView::new(view! {
                    Accordion(
                        value = multi_bind,
                        selection = AccordionSelection::Multiple,
                    ) {
                        AccordionItem(value = "shortcuts") {
                            AccordionTrigger(icon = IconName::Type) { {"Keyboard Navigation"} }
                            AccordionContent {
                                text(class = "cb-card__desc") {
                                    {"Full WAI-ARIA focus roving and Escape/Enter shortcuts across all overlays."}
                                }
                            }
                        }
                        AccordionItem(value = "themes") {
                            AccordionTrigger(icon = IconName::Palette) { {"Built-In Themes"} }
                            AccordionContent {
                                text(class = "cb-card__desc") {
                                    {"Bamboo, Retro, Neon, Macaron, High Contrast, and Aero in both Light and Dark modes."}
                                }
                            }
                        }
                    }
                }),
            )}
        }
    })
}

pub fn render_hover_card(ctx: StoryCtx) -> AnyView {
    AnyView::new(view! {
        {story_card(
            "HoverCard (Delayed Contact & Link Preview)",
            "Hover or focus over either trigger to reveal an elevated preview card without stealing focus.",
            AnyView::new(view! {
                row(class = "cb-row") {
                    HoverCard {
                        HoverCardTrigger {
                            Link(
                                href = Signal::stored_local("mailto:clara@gandesktop.org".to_owned()),
                                on_open = UnsyncCallback::new(move |url: String| {
                                    ctx.log(format!("Clicked contact link → {url}"));
                                }),
                            ) { {"@clara.lindqvist"} }
                        }
                        HoverCardContent {
                            column(class = "cb-hover-card") {
                                row(class = "cb-row") {
                                    Avatar(size = AvatarSize::Md, label = "Clara Lindqvist".to_owned())
                                    column {
                                        text(class = "cb-card__title") { {"Clara Lindqvist"} }
                                        text(class = "cb-card__desc") { {"Wayland & Design Systems Lead"} }
                                    }
                                }
                                text(class = "cb-card__desc") {
                                    {"Available · Next meeting: Architecture Review at 14:30 CET."}
                                }
                                row(class = "cb-row") {
                                    Tag(tone = TagTone::Success, size = TagSize::Xs) { {"Accepted"} }
                                    Tag(tone = TagTone::Secondary, size = TagSize::Xs) { {"Organizer"} }
                                }
                            }
                        }
                    }
                    HoverCard {
                        HoverCardTrigger {
                            Tag(tone = TagTone::Primary, icon = IconName::Calendar) { {"Hover for event preview"} }
                        }
                        HoverCardContent {
                            column(class = "cb-hover-card") {
                                text(class = "cb-card__title") { {"Weekly Design System Review"} }
                                text(class = "cb-card__desc") { {"Thu, Dec 24 · 14:00 – 15:00 · Room 4B"} }
                                text(class = "cb-card__desc") { {"Reviewing P1 component parity & Calendar E2E polish."} }
                            }
                        }
                    }
                }
            }),
        )}
    })
}

pub fn render_overflow_toolbar(ctx: StoryCtx) -> AnyView {
    let budget = RwSignal::new_local(3usize);
    let actions = Signal::stored_local(vec![
        OverflowAction::new(
            "new",
            "New Event",
            UnsyncCallback::new(move |()| {
                ctx.log("OverflowToolbar → New Event");
            }),
        )
        .icon(IconName::Plus)
        .variant(ButtonVariant::Default),
        OverflowAction::new(
            "sync",
            "Sync",
            UnsyncCallback::new(move |()| {
                ctx.log("OverflowToolbar → Sync");
            }),
        )
        .icon(IconName::RefreshCw),
        OverflowAction::new(
            "share",
            "Share",
            UnsyncCallback::new(move |()| {
                ctx.log("OverflowToolbar → Share");
            }),
        )
        .icon(IconName::ExternalLink),
        OverflowAction::new(
            "export",
            "Export ICS",
            UnsyncCallback::new(move |()| {
                ctx.log("OverflowToolbar → Export ICS");
            }),
        )
        .icon(IconName::Download),
        OverflowAction::new(
            "print",
            "Print",
            UnsyncCallback::new(move |()| {
                ctx.log("OverflowToolbar → Print");
            }),
        )
        .icon(IconName::FileText),
        OverflowAction::new(
            "delete",
            "Delete Calendar",
            UnsyncCallback::new(move |()| {
                ctx.log("OverflowToolbar → Delete Calendar");
                notifications::warning("Deleted demo calendar");
            }),
        )
        .icon(IconName::Trash)
        .destructive(true),
    ]);

    AnyView::new(view! {
        {story_card(
            "OverflowToolbar (Dynamic Visible Budget + Overflow Menu)",
            "Adjust the visible action budget to see trailing actions fold smoothly into the `...` overflow popover.",
            AnyView::new(view! {
                column(class = "cb-col") {
                    row(class = "cb-row") {
                        text(class = "cb-field-label") { {"Max visible inline actions:"} }
                        Button(
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Xs,
                            on:click = move |_| budget.set(2),
                        ) { {"2"} }
                        Button(
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Xs,
                            on:click = move |_| budget.set(3),
                        ) { {"3"} }
                        Button(
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Xs,
                            on:click = move |_| budget.set(4),
                        ) { {"4"} }
                        Button(
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Xs,
                            on:click = move |_| budget.set(6),
                        ) { {"All (6)"} }
                        box(class = "cb-readout") {
                            {move || format!("Visible: {} · In overflow menu: {}", budget.get(), 6usize.saturating_sub(budget.get()))}
                        }
                    }
                    OverflowToolbar(
                        actions = actions,
                        max_visible = Signal::derive_local(move || budget.get()),
                    )
                }
            }),
        )}
    })
}

pub fn render_buttons_and_clipboard(ctx: StoryCtx) -> AnyView {
    let busy = RwSignal::new_local(false);
    let pinned = RwSignal::new_local(true);

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Button Variants & Sizes",
                "Standard GDS buttons with semantic emphasis, icons, loading spinner, and toggled states.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        row(class = "cb-row") {
                            Button(
                                variant = ButtonVariant::Default,
                                icon = IconName::Plus,
                                on:click = move |_| ctx.log("Clicked Default button"),
                            ) { {"Primary"} }
                            Button(
                                variant = ButtonVariant::Secondary,
                                on:click = move |_| ctx.log("Clicked Secondary button"),
                            ) { {"Secondary"} }
                            Button(
                                variant = ButtonVariant::Outline,
                                icon = IconName::Pencil,
                                on:click = move |_| ctx.log("Clicked Outline button"),
                            ) { {"Outline"} }
                            Button(
                                variant = ButtonVariant::Ghost,
                                on:click = move |_| ctx.log("Clicked Ghost button"),
                            ) { {"Ghost"} }
                            Button(
                                variant = ButtonVariant::Destructive,
                                icon = IconName::Trash,
                                on:click = move |_| ctx.log("Clicked Destructive button"),
                            ) { {"Delete"} }
                        }
                        row(class = "cb-row") {
                            Button(variant = ButtonVariant::Outline, size = ButtonSize::Xs) { {"XS"} }
                            Button(variant = ButtonVariant::Outline, size = ButtonSize::Sm) { {"Small"} }
                            Button(variant = ButtonVariant::Outline, size = ButtonSize::Md) { {"Medium"} }
                            Button(variant = ButtonVariant::Outline, size = ButtonSize::Lg) { {"Large"} }
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Sm,
                                icon = IconName::RefreshCw,
                                loading = Signal::derive_local(move || busy.get()),
                                on:click = move |_| {
                                    busy.update(|v| *v = !*v);
                                    ctx.log(format!("Loading state → {}", busy.get_untracked()));
                                },
                            ) { {"Toggle Loading"} }
                            IconButton(
                                icon = IconName::Pin,
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::IconSm,
                                toggled = Signal::derive_local(move || pinned.get()),
                                label = "Toggle Pin".to_owned(),
                                on:click = move |_| {
                                    pinned.update(|v| *v = !*v);
                                    ctx.log(format!("Pinned → {}", pinned.get_untracked()));
                                },
                            )
                        }
                    }
                }),
            )}
            {story_card(
                "CopyButton (GPUI Kit Clipboard)",
                "One-click Wayland clipboard copy with temporary Check confirmation icon.",
                AnyView::new(view! {
                    row(class = "cb-row") {
                        CopyButton(
                            value = Signal::stored_local("https://gandesktop.org/calendar/feed.ics".to_owned()),
                            label = Signal::stored_local("Copy Feed URL".to_owned()),
                            copied_label = Signal::stored_local("Copied!".to_owned()),
                            on_copied = UnsyncCallback::new(move |val: String| {
                                ctx.log(format!("Copied \"{val}\""));
                                notifications::info("Copied feed URL to clipboard");
                            }),
                        )
                        CopyButton(
                            value = Signal::stored_local("urn:gds:sync:work:42".to_owned()),
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::IconSm,
                            tooltip = Signal::stored_local("Copy Sync Token".to_owned()),
                            on_copied = UnsyncCallback::new(move |val: String| {
                                ctx.log(format!("Copied token {val}"));
                            }),
                        )
                    }
                }),
            )}
        }
    })
}

pub fn render_tabs(ctx: StoryCtx) -> AnyView {
    let underline_tab = RwSignal::new_local("overview".to_owned());
    let pill_tab = RwSignal::new_local("files".to_owned());
    let outline_tab = RwSignal::new_local("general".to_owned());
    let seg_tab = RwSignal::new_local("details".to_owned());

    let bind = |sig: RwSignal<String, LocalStorage>, name: &'static str| {
        Binding::controlled(
            Signal::derive_local(move || sig.get()),
            move |next: String| {
                ctx.log(format!("{name} tab → {next}"));
                sig.set(next);
            },
        )
    };

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Underline (Default) with TabsContent",
                "Standard horizontal underline tab bar with icon, count badge, and linked WAI-ARIA panels.",
                AnyView::new(view! {
                    Tabs(value = bind(underline_tab, "Underline")) {
                        TabsList(variant = TabsVariant::Underline) {
                            TabsTrigger(value = "overview", icon = IconName::Sparkles) { {"Overview"} }
                            TabsTrigger(
                                value = "issues",
                                icon = IconName::CircleAlert,
                                badge = Signal::stored_local(Some("12".to_owned())),
                            ) { {"Issues"} }
                            TabsTrigger(value = "settings", icon = IconName::Settings) { {"Settings"} }
                        }
                        TabsContent(value = "overview") {
                            box(class = "cb-readout") { {"Overview panel — arrow keys rove across triggers automatically."} }
                        }
                        TabsContent(value = "issues") {
                            box(class = "cb-readout") { {"12 open issues tracked in this milestone."} }
                        }
                        TabsContent(value = "settings") {
                            box(class = "cb-readout") { {"Workspace settings panel."} }
                        }
                    }
                }),
            )}
            {story_card(
                "Pill, Outline & Segmented Variants",
                "GPUI Kit TabVariant parity: Pill, Outline, and full-width Segmented bars.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        Tabs(value = bind(pill_tab, "Pill")) {
                            TabsList(variant = TabsVariant::Pill, size = TabsSize::Sm) {
                                TabsTrigger(value = "files", icon = IconName::Files) { {"Files"} }
                                TabsTrigger(value = "images", icon = IconName::Images) { {"Images"} }
                                TabsTrigger(value = "mail", icon = IconName::MessageSquare) { {"Mail"} }
                            }
                        }
                        Tabs(value = bind(outline_tab, "Outline")) {
                            TabsList(variant = TabsVariant::Outline, size = TabsSize::Sm) {
                                TabsTrigger(value = "general") { {"General"} }
                                TabsTrigger(value = "sync") { {"CalDAV Sync"} }
                                TabsTrigger(value = "shortcuts") { {"Shortcuts"} }
                            }
                        }
                        Tabs(value = bind(seg_tab, "Segmented")) {
                            TabsList(variant = TabsVariant::Segmented, size = TabsSize::Sm, full_width = true) {
                                TabsTrigger(value = "details") { {"Details"} }
                                TabsTrigger(
                                    value = "tasks",
                                    badge = Signal::stored_local(Some("4".to_owned())),
                                ) { {"Tasks"} }
                                TabsTrigger(value = "history") { {"History"} }
                            }
                        }
                    }
                }),
            )}
        }
    })
}

pub fn render_popover(ctx: StoryCtx) -> AnyView {
    let anchored_open = RwSignal::new_local(false);
    let anchor_ref = NodeRef::new();
    let rect_anchor = RwSignal::new_local(Option::<PopoverRect>::None);
    let rect_gen = RwSignal::new_local(0_u64);

    let anchored_bind = Binding::controlled(
        Signal::derive_local(move || anchored_open.get()),
        move |next: bool| anchored_open.set(next),
    );
    let rect_bind = Binding::controlled(
        Signal::derive_local(move || rect_anchor.get()),
        move |next: Option<PopoverRect>| rect_anchor.set(next),
    );

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "AnchoredPopover",
                "Floating panel anchored to a trigger button with outside-press and Escape dismissal.",
                AnyView::new(view! {
                    box {
                        Button(
                            node_ref = anchor_ref,
                            variant = ButtonVariant::Outline,
                            icon = IconName::MessageSquare,
                            on:click = move |_| {
                                anchored_open.update(|o| *o = !*o);
                                ctx.log("Toggled AnchoredPopover");
                            },
                        ) { {"Open Anchored Popover"} }
                        AnchoredPopover(
                            anchor = anchor_ref,
                            open = anchored_bind,
                            placement = Signal::stored_local(Placement::new(Side::Bottom, Align::Start)),
                            label = Signal::stored_local("Quick inspect".to_owned()),
                        ) {
                            column(class = "cb-popover-pad") {
                                row(class = "cb-row") {
                                    Tag(tone = TagTone::Primary, size = TagSize::Xs) { {"Wayland"} }
                                    text(class = "cb-card__title") { {"Anchored Surface"} }
                                }
                                text(class = "cb-card__desc") {
                                    {"Positioned automatically via zgui AnchoredSurface with viewport flip and transient dismissal."}
                                }
                                row(class = "cb-row") {
                                    Button(
                                        variant = ButtonVariant::Default,
                                        size = ButtonSize::Xs,
                                        on:click = move |_| {
                                            anchored_open.set(false);
                                            ctx.log("Closed AnchoredPopover");
                                        },
                                    ) { {"Done"} }
                                }
                            }
                        }
                    }
                }),
            )}
            {story_card(
                "RectPopover (Click-Anywhere Virtual Anchor)",
                "Click anywhere inside the dashed area to spawn a floating RectPopover at pointer coordinates.",
                AnyView::new(view! {
                    box {
                        column(
                            class = "cb-click-canvas",
                            on:click = move |ev: &mut EventCx<'_, events::Click>| {
                                let (x, y) = (ev.position.x.0, ev.position.y.0);
                                rect_gen.update(|g| *g += 1);
                                rect_anchor.set(Some(PopoverRect::point(x, y)));
                                ctx.log(format!("RectPopover opened at ({x:.0}, {y:.0})"));
                            },
                        ) {
                            Icon(name = IconName::MousePointer, size = 18.0)
                            text { {"Click anywhere here to anchor a RectPopover"} }
                        }
                        RectPopover(
                            anchor = rect_bind,
                            generation = Signal::derive_local(move || rect_gen.get()),
                            placement = Signal::stored_local(Placement::new(Side::Right, Align::Start)),
                            label = Signal::stored_local("Coordinate Popover".to_owned()),
                        ) {
                            column(class = "cb-popover-pad") {
                                text(class = "cb-card__title") { {"Virtual Rect Popover"} }
                                text(class = "cb-card__desc") {
                                    {"Retains anchor bounds during exit animations so leaving surfaces never jump."}
                                }
                                Button(
                                    variant = ButtonVariant::Outline,
                                    size = ButtonSize::Xs,
                                    on:click = move |_| rect_anchor.set(None),
                                ) { {"Close"} }
                            }
                        }
                    }
                }),
            )}
        }
    })
}

pub fn render_tree_view(ctx: StoryCtx) -> AnyView {
    let selected = RwSignal::new_local(Some("cal-work".to_owned()));
    let mut init_expanded = HashSet::new();
    init_expanded.insert("acct-local".to_owned());
    init_expanded.insert("acct-caldav".to_owned());
    let expanded = RwSignal::new_local(init_expanded);

    let items = Signal::stored_local(vec![
        TreeItem::new("acct-local", "Local Calendars")
            .icon(IconName::HardDrive)
            .children([
                TreeItem::new("cal-work", "Work")
                    .swatch("var(--gds-primary)")
                    .badge("12"),
                TreeItem::new("cal-personal", "Personal")
                    .swatch("var(--gds-success)")
                    .badge("7"),
            ]),
        TreeItem::new("acct-caldav", "CalDAV (Nextcloud)")
            .icon(IconName::Server)
            .children([
                TreeItem::new("cal-oss", "Wayland OSS")
                    .swatch("var(--gds-warning)")
                    .badge("8"),
                TreeItem::new("cal-holidays", "Public Holidays")
                    .icon(IconName::Lock)
                    .badge("4"),
            ]),
        TreeItem::new("acct-archived", "Archived (disabled)")
            .icon(IconName::Archive)
            .disabled(true),
    ]);

    let sel_bind = Binding::controlled(
        Signal::derive_local(move || selected.get()),
        move |next: Option<String>| {
            if let Some(ref id) = next {
                ctx.log(format!("Tree selected → {id}"));
            }
            selected.set(next);
        },
    );
    let exp_bind = Binding::controlled(
        Signal::derive_local(move || expanded.get()),
        move |next: HashSet<String>| expanded.set(next),
    );

    let mut init_checked = HashSet::new();
    init_checked.insert("cal-work".to_owned());
    let checked = RwSignal::new_local(init_checked);
    let chk_bind = Binding::controlled(
        Signal::derive_local(move || checked.get()),
        move |next: HashSet<String>| {
            ctx.log(format!("Tree checked count → {}", next.len()));
            checked.set(next);
        },
    );

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "TreeView (WAI-ARIA Keyboard Navigation)",
                "Focus the tree and use Up/Down/Left/Right/Home/End/Enter to navigate and fold folders.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        box(class = "cb-tree-box") {
                            TreeView(
                                items = items,
                                selected = sel_bind,
                                expanded = exp_bind,
                                label = Signal::stored_local("Calendar accounts".to_owned()),
                            )
                        }
                        box(class = "cb-readout") {
                            {move || {
                                format!(
                                    "Selected: {} · Expanded folders: {}",
                                    selected.get().unwrap_or_else(|| "none".to_owned()),
                                    expanded.with(HashSet::len),
                                )
                            }}
                        }
                    }
                }),
            )}
            {story_card(
                "Checkable TreeView (Cascading Tri-State Checkboxes)",
                "Parent folders automatically show indeterminate (`−`) when partially checked; toggling a folder cascades to all enabled leaves.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        box(class = "cb-tree-box") {
                            TreeView(
                                items = items,
                                default_expanded = ["acct-local".to_owned(), "acct-caldav".to_owned()].into_iter().collect::<HashSet<String>>(),
                                checkable = true,
                                checked = chk_bind,
                                label = Signal::stored_local("Visible calendars".to_owned()),
                            )
                        }
                        box(class = "cb-readout") {
                            {move || {
                                let mut ids: Vec<String> = checked.get().into_iter().collect();
                                ids.sort();
                                format!("Checked leaves ({}): {}", ids.len(), ids.join(", "))
                            }}
                        }
                    }
                }),
            )}
        }
    })
}

pub fn render_description_list(_ctx: StoryCtx) -> AnyView {
    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Horizontal Bordered DescriptionList",
                "Structured key-value rows modeled after GPUI Kit DescriptionList.",
                AnyView::new(view! {
                    DescriptionList(
                        layout = DescriptionLayout::Horizontal,
                        size = DescriptionSize::Md,
                        bordered = true,
                    ) {
                        DescriptionRow(label = "Application", icon = IconName::Calendar) {
                            {"GDS Calendar 0.0.9"}
                        }
                        DescriptionRow(label = "Protocol", icon = IconName::Globe) {
                            {"RFC 5545 · CalDAV RFC 4791 · Sync RFC 6578"}
                        }
                        DescriptionRow(label = "Renderer", icon = IconName::Sparkles) {
                            {"zgui + wgpu + Vello + Stylo CSS"}
                        }
                        DescriptionRow(label = "Status", icon = IconName::ShieldCheck) {
                            Tag(tone = TagTone::Success, size = TagSize::Xs) { {"Synced"} }
                        }
                    }
                }),
            )}
            {story_card(
                "Vertical Compact DescriptionList",
                "Stacked label/value rows ideal for narrow inspector sidebars.",
                AnyView::new(view! {
                    DescriptionList(
                        layout = DescriptionLayout::Vertical,
                        size = DescriptionSize::Sm,
                        bordered = true,
                    ) {
                        DescriptionRow(label = "Storage Root") {
                            {"~/.local/share/gds/calendars"}
                        }
                        DescriptionRow(label = "Sync Token") {
                            {"urn:gds:sync:work:13"}
                        }
                    }
                }),
            )}
        }
    })
}

pub fn render_disclosure_and_menus(ctx: StoryCtx) -> AnyView {
    let expanded = RwSignal::new_local(true);
    let show_grid = RwSignal::new_local(true);

    let menu_builder: Rc<dyn Fn() -> MenuModel> = Rc::new(move || {
        let mut model = MenuModel::new();
        model.label("Demo Actions");
        model.item(
            "Duplicate Entry",
            Some(IconName::Copy),
            None,
            false,
            false,
            UnsyncCallback::new(move |()| {
                ctx.log("Context menu → Duplicate Entry");
                notifications::info("Duplicated entry");
            }),
        );
        model.checkbox(
            "Show Alignment Grid",
            show_grid.get_untracked(),
            false,
            UnsyncCallback::new(move |next: bool| {
                show_grid.set(next);
                ctx.log(format!("Show Alignment Grid → {next}"));
            }),
        );
        model.separator();
        model.item(
            "Delete Item",
            Some(IconName::Trash),
            None,
            false,
            true,
            UnsyncCallback::new(move |()| {
                ctx.log("Context menu → Delete Item");
                notifications::warning("Deleted item (demo)");
            }),
        );
        model
    });

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Disclosure & DisclosureIcon",
                "140ms smooth-rotating chevron paired with collapsible content.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        row(class = "cb-row") {
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Sm,
                                on:click = move |_| expanded.update(|e| *e = !*e),
                            ) {
                                DisclosureIcon(open = Signal::derive_local(move || expanded.get()), size = 14.0)
                                text { {"Toggle Standalone Chevron"} }
                            }
                        }
                        Disclosure(
                            default_open = true,
                            show_icon = true,
                            header = || {
                                AnyView::new(view! { text(class = "cb-card__title") { {"Advanced Sync Parameters"} } })
                            },
                            content = || {
                                AnyView::new(view! {
                                    box(class = "cb-readout") {
                                        {"ETag optimistic concurrency + RFC 6578 sync-token incremental delta pull."}
                                    }
                                })
                            },
                        )
                    }
                }),
            )}
            {story_card(
                "ContextMenuHost",
                "Right-click (or press Shift+F10) inside the target surface to open a model-driven GDS context menu.",
                AnyView::new(view! {
                    ContextMenuHost(model = menu_builder) {
                        column(class = "cb-click-canvas") {
                            Icon(name = IconName::Menu, size = 18.0)
                            text { {"Right-click here to open the context menu"} }
                            text { {move || format!("Grid enabled: {}", show_grid.get())} }
                        }
                    }
                }),
            )}
        }
    })
}
