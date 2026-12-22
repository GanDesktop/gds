//! Story dispatcher, shared card helpers, and the Overview / Live Design Tokens story.

mod controls;
mod feedback;
mod fields;
mod forms;
mod layout;
mod p2_rich;
mod primitives;

use gds::ui::{IconName, IconProps, TagProps, TagSize, TagTone};
use zgui::{prelude::*, view, vocab::Role};

use crate::catalog::{STORIES, StoryId, meta_of};

#[derive(Clone, Copy)]
pub struct StoryCtx {
    pub active_story: RwSignal<StoryId, LocalStorage>,
    pub palette_open: RwSignal<bool, LocalStorage>,
    pub palette_gen: RwSignal<u64, LocalStorage>,
    pub status_log: RwSignal<String, LocalStorage>,
}

impl StoryCtx {
    pub fn log(self, message: impl Into<String>) {
        self.status_log.set(message.into());
    }

    pub fn navigate(self, id: StoryId) {
        self.active_story.set(id);
        self.log(format!("Viewing {}", meta_of(id).title));
    }

    pub fn open_palette(self) {
        self.palette_gen.update(|g| *g += 1);
        self.palette_open.set(true);
    }
}

pub fn story_card(title: &'static str, description: &'static str, body: AnyView) -> AnyView {
    AnyView::new(view! {
        column(class = "cb-card") {
            column(class = "cb-card__head") {
                text(class = "cb-card__title") { {title} }
                text(class = "cb-card__desc") { {description} }
            }
            {body}
        }
    })
}

pub fn render_story(id: StoryId, ctx: StoryCtx) -> AnyView {
    let meta = meta_of(id);
    let content = match id {
        StoryId::Welcome => render_welcome(ctx),
        StoryId::AvatarAndGroup => primitives::render_avatar_and_group(ctx),
        StoryId::BadgeAndTag => primitives::render_badge_and_tag(ctx),
        StoryId::CardAndGroupBox => primitives::render_card_and_group_box(ctx),
        StoryId::EmptyState => primitives::render_empty_state(ctx),
        StoryId::KbdAndSeparator => primitives::render_kbd_and_separator(ctx),
        StoryId::Link => primitives::render_link(ctx),
        StoryId::ProgressAndRing => p2_rich::render_progress_and_ring(ctx),
        StoryId::SkeletonAndOverlay => p2_rich::render_skeleton_and_overlay(ctx),
        StoryId::SpinnerAndCapacity => primitives::render_spinner_and_capacity(ctx),
        StoryId::Icons => primitives::render_icons(ctx),
        StoryId::Accordion => controls::render_accordion(ctx),
        StoryId::ButtonsAndClipboard => controls::render_buttons_and_clipboard(ctx),
        StoryId::HoverCard => controls::render_hover_card(ctx),
        StoryId::SelectableAndMarkdown => p2_rich::render_selectable_and_markdown(ctx),
        StoryId::OverflowToolbar => controls::render_overflow_toolbar(ctx),
        StoryId::Tabs => controls::render_tabs(ctx),
        StoryId::Popover => controls::render_popover(ctx),
        StoryId::TreeView => controls::render_tree_view(ctx),
        StoryId::DescriptionList => controls::render_description_list(ctx),
        StoryId::DisclosureAndMenus => controls::render_disclosure_and_menus(ctx),
        StoryId::ResizablePanels => layout::render_resizable_panels(ctx),
        StoryId::CheckboxAndSwitch => forms::render_checkbox_and_switch(ctx),
        StoryId::FormField => forms::render_form_field(ctx),
        StoryId::MultiSelect => forms::render_multi_select(ctx),
        StoryId::SelectAndSearchChoice => forms::render_select_and_search(ctx),
        StoryId::RadioAndToggleGroup => forms::render_radio_and_toggle_group(ctx),
        StoryId::SegmentedControl => forms::render_segmented_control(ctx),
        StoryId::ColorPicker => forms::render_color_picker(ctx),
        StoryId::InputAndPassword => fields::render_input_and_password(ctx),
        StoryId::NumberInput => fields::render_number_input(ctx),
        StoryId::TimeAndDatePickers => fields::render_time_and_date_pickers(ctx),
        StoryId::CalendarPickers => fields::render_calendar_pickers(ctx),
        StoryId::TagsAndTextarea => fields::render_tags_and_textarea(ctx),
        StoryId::AlertDialog => feedback::render_alert_dialog(ctx),
        StoryId::CommandPalette => feedback::render_command_palette(ctx),
        StoryId::ModalAndConfirm => feedback::render_modal_and_confirm(ctx),
        StoryId::Sheet => feedback::render_sheet(ctx),
        StoryId::BannerAndToasts => feedback::render_banner_and_toasts(ctx),
        StoryId::StatusPopover => feedback::render_status_popover(ctx),
    };

    AnyView::new(view! {
        column(class = "cb-stage") {
            column(class = "cb-hero") {
                row(class = "cb-hero__eyebrow") {
                    Tag(tone = TagTone::Primary, size = TagSize::Xs) {
                        {meta.category.layer_tag()}
                    }
                    Tag(size = TagSize::Xs, tabular = true) {
                        {format!("{} stories", STORIES.len())}
                    }
                }
                text(class = "cb-hero__title") { {meta.title} }
                text(class = "cb-hero__subtitle") { {meta.subtitle} }
            }
            {content}
        }
    })
}

const TOKEN_SWATCHES: &[(&str, &str)] = &[
    ("--gds-content", "cb-token-swatch cb-token-swatch--content"),
    ("--gds-surface", "cb-token-swatch cb-token-swatch--surface"),
    ("--gds-panel", "cb-token-swatch cb-token-swatch--panel"),
    ("--gds-control", "cb-token-swatch cb-token-swatch--control"),
    ("--gds-primary", "cb-token-swatch cb-token-swatch--primary"),
    (
        "--gds-selection",
        "cb-token-swatch cb-token-swatch--selection",
    ),
    ("--gds-hover", "cb-token-swatch cb-token-swatch--hover"),
    ("--gds-success", "cb-token-swatch cb-token-swatch--success"),
    ("--gds-warning", "cb-token-swatch cb-token-swatch--warning"),
    ("--gds-error", "cb-token-swatch cb-token-swatch--error"),
    ("--gds-border", "cb-token-swatch cb-token-swatch--border"),
    (
        "--gds-foreground",
        "cb-token-swatch cb-token-swatch--foreground",
    ),
];

const FEATURED_STORIES: &[StoryId] = &[
    StoryId::Tabs,
    StoryId::Sheet,
    StoryId::ResizablePanels,
    StoryId::MultiSelect,
    StoryId::CalendarPickers,
    StoryId::ColorPicker,
    StoryId::TreeView,
    StoryId::CommandPalette,
];

fn render_welcome(ctx: StoryCtx) -> AnyView {
    let featured: Vec<AnyView> = FEATURED_STORIES
        .iter()
        .copied()
        .map(|id| {
            let meta = meta_of(id);
            AnyView::new(view! {
                column(
                    class = "cb-quick-card",
                    a11y:role = Role::Button,
                    a11y:label = meta.title.to_owned(),
                    on:click = move |_| ctx.navigate(id),
                ) {
                    row(class = "cb-quick-card__head") {
                        Icon(name = meta.icon, size = 15.0)
                        text { {meta.title} }
                    }
                    text(class = "cb-quick-card__desc") { {meta.subtitle} }
                }
            })
        })
        .collect();

    let swatches: Vec<AnyView> = TOKEN_SWATCHES
        .iter()
        .map(|&(name, swatch_cls)| {
            AnyView::new(view! {
                row(class = "cb-token-tile") {
                    box(class = swatch_cls, a11y:hidden = true) {}
                    text(class = "cb-token-name") { {name} }
                }
            })
        })
        .collect();

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Quick Jump — Highlighted GPUI Kit Parity Components",
                "Switch themes (Bamboo, Retro, Neon, Macaron, High Contrast, Aero) and Light/Dark modes in the toolbar above.",
                AnyView::new(view! {
                    row(class = "cb-row cb-row--stretch") { {featured} }
                }),
            )}
            {story_card(
                "Live Semantic Palette Tokens",
                "Every GDS component derives its surfaces, focus contours, and semantic states strictly from these live CSS variables.",
                AnyView::new(view! {
                    row(class = "cb-token-grid") { {swatches} }
                }),
            )}
            {story_card(
                "Shared UI Acyclic Layer Architecture",
                "Enforced mechanically by `tests/architecture_invariants.rs` (`shared_ui_acyclic_layer_dag`).",
                AnyView::new(view! {
                    row(class = "cb-row") {
                        Tag(tone = TagTone::Default) { {"0 · primitives"} }
                        Icon(name = IconName::ArrowRight, size = 12.0)
                        Tag(tone = TagTone::Default) { {"1 · interaction"} }
                        Icon(name = IconName::ArrowRight, size = 12.0)
                        Tag(tone = TagTone::Primary) { {"2 · controls"} }
                        Icon(name = IconName::ArrowRight, size = 12.0)
                        Tag(tone = TagTone::Secondary) { {"3 · layout / 4 · forms"} }
                        Icon(name = IconName::ArrowRight, size = 12.0)
                        Tag(tone = TagTone::Success) { {"5 · feedback"} }
                        Icon(name = IconName::ArrowRight, size = 12.0)
                        Tag(tone = TagTone::Warning) { {"6 · views"} }
                    }
                }),
            )}
        }
    })
}
