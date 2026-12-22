//! Editing tools, selection style and document properties.

mod animation;
mod style;

pub(super) use style::{CustomSizes, Dimension};

use animation::AnimationInspectorProps;

use gds::{
    i18n::text,
    ui::{
        DescriptionListProps, DescriptionRowProps, DescriptionSize, DescriptionValueAlign,
        IconButtonProps, IconName, TagProps, TagSize, TagTone,
        button::{ButtonProps, ButtonSize, ButtonVariant},
    },
};
use zgui::{prelude::*, reactive::RenderEffect};

use super::{
    ActivePopover, Page,
    chrome::button,
    commands::{Command, tool_shortcut},
};
use crate::{
    entities::{
        document::{AnnotationId, DocumentState},
        metadata::MetadataState,
    },
    features::edit_canvas::{StyleTarget, ToolMode},
    shared::format::format_byte_size,
};
use style::StyleControlsProps;

pub(super) const WIDTH: f32 = 216.0;

#[derive(Clone, PartialEq, Eq)]
enum StyleScope {
    Tool(ToolMode),
    Objects(Vec<AnnotationId>),
    TextDraft(Vec<AnnotationId>),
    Crop,
}

impl StyleScope {
    const fn target(&self) -> StyleTarget {
        match self {
            Self::Tool(_) => StyleTarget::Tool,
            Self::Objects(_) => StyleTarget::Objects,
            Self::TextDraft(_) => StyleTarget::TextDraft,
            Self::Crop => StyleTarget::Crop,
        }
    }

    const fn heading_key(&self) -> &'static str {
        match self {
            Self::Tool(_) => "inspector-tool-style",
            Self::Objects(_) | Self::TextDraft(_) => "inspector-object-style",
            Self::Crop => "tool-crop",
        }
    }
}

fn tool_icon(mode: ToolMode) -> IconName {
    match mode {
        ToolMode::Pointer => IconName::MousePointer,
        ToolMode::Pan => IconName::Hand,
        ToolMode::Eyedropper => IconName::Pipette,
        ToolMode::Crop => IconName::Crop,
        ToolMode::Rect => IconName::Square,
        ToolMode::Ellipse => IconName::Circle,
        ToolMode::Arrow => IconName::ArrowUpRight,
        ToolMode::Line => IconName::Minus,
        ToolMode::Brush => IconName::Pencil,
        ToolMode::Highlighter => IconName::Highlighter,
        ToolMode::Text => IconName::Type,
        ToolMode::Number => IconName::CircleNumber1,
        ToolMode::Mosaic => IconName::Grid2x2,
        ToolMode::Blur => IconName::Droplet,
        ToolMode::Spotlight => IconName::Focus,
    }
}

#[component]
pub(super) fn SectionHeading(#[prop(into)] label: Signal<String, LocalStorage>) -> impl IntoView {
    view! {
        text(
            class = "images-heading",
            a11y:role = Role::Heading,
            a11y:label = move || label.get(),
        ) {{move || label.get()}}
    }
}

fn fact_row(key: &'static str, value: String) -> AnyView {
    let a11y_value = value.clone();
    AnyView::new(view! {
        DescriptionRow(label = Signal::derive_local(move || text(key))) {
            text(
                class = "images-value",
                a11y:role = Role::Label,
                a11y:label = a11y_value,
            ) {{value}}
        }
    })
}

fn build_facts_sections(
    dimensions: Option<(u32, u32)>,
    metadata: Option<&MetadataState>,
) -> Vec<AnyView> {
    let mut sections = Vec::new();
    if let Some(metadata) = metadata {
        let technical = &metadata.bundle.technical;
        let exif = &metadata.bundle.exif;
        let profile = technical.icc_profile_name.clone().unwrap_or_else(|| {
            if technical.has_icc_profile {
                "ICC".to_owned()
            } else {
                "sRGB".to_owned()
            }
        });
        let technical_rows: Vec<AnyView> = [
            ("field-format", Some(technical.format.label().to_owned())),
            (
                "field-dimensions",
                dimensions.map(|(width, height)| format!("{width} × {height} px")),
            ),
            (
                "field-file-size",
                Some(
                    technical
                        .file_bytes
                        .map_or_else(|| "—".to_owned(), format_byte_size),
                ),
            ),
            (
                "field-frames",
                technical
                    .frame_count
                    .filter(|&count| count > 1)
                    .map(|count| count.to_string()),
            ),
            ("field-color-type", Some(technical.color_type.clone())),
            ("field-color-profile", Some(profile)),
            (
                "field-orientation",
                (technical.orientation > 1).then(|| technical.orientation.to_string()),
            ),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.map(|v| fact_row(key, v)))
        .collect();
        if !technical_rows.is_empty() {
            sections.push(AnyView::new(view! {
                DescriptionList(
                    size = DescriptionSize::Sm,
                    align = DescriptionValueAlign::End,
                ) {
                    {technical_rows}
                }
            }));
        }
        if !exif.is_empty() {
            sections.push(AnyView::new(view! {
                SectionHeading(label = Signal::derive_local(|| text("inspector-camera")))
            }));
            let camera = [exif.camera_make.as_deref(), exif.camera_model.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ");
            let exposure = [exif.exposure_time.as_deref(), exif.f_number.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
            let exif_rows: Vec<AnyView> = [
                ("field-camera", (!camera.is_empty()).then_some(camera)),
                ("field-lens", exif.lens_model.clone()),
                ("field-iso", exif.iso.map(|iso| iso.to_string())),
                ("field-exposure", (!exposure.is_empty()).then_some(exposure)),
                ("field-focal-length", exif.focal_length.clone()),
            ]
            .into_iter()
            .filter_map(|(key, value)| value.map(|v| fact_row(key, v)))
            .collect();
            if !exif_rows.is_empty() {
                sections.push(AnyView::new(view! {
                    DescriptionList(
                        size = DescriptionSize::Sm,
                        align = DescriptionValueAlign::End,
                    ) {
                        {exif_rows}
                    }
                }));
            }
        }
    }
    if dimensions.is_none() {
        sections.push(AnyView::new(view! {
            text(class = "images-muted") {{move || text("empty-title")}}
        }));
    }
    sections
}

fn build_metadata_summary_rows(metadata: Option<&MetadataState>) -> Vec<AnyView> {
    let mut rows = Vec::new();
    let Some(meta) = metadata else {
        return rows;
    };
    let fields = [
        ("metadata-field-title", meta.draft.title.clone()),
        ("metadata-field-artist", meta.draft.artist.clone()),
        (
            "metadata-field-rating",
            meta.draft.rating.map(|r| format!("{r}★")),
        ),
    ];
    for (key, value) in fields {
        if let Some(value) = value {
            rows.push(fact_row(key, value));
        }
    }
    if !meta.tags.is_empty() {
        let tag_pills: Vec<AnyView> = meta
            .tags
            .iter()
            .cloned()
            .map(|tag| {
                AnyView::new(view! {
                    Tag(size = TagSize::Xs, tone = TagTone::Secondary) { {tag} }
                })
            })
            .collect();
        rows.push(AnyView::new(view! {
            DescriptionRow(label = Signal::derive_local(|| text("metadata-field-tags"))) {
                {tag_pills}
            }
        }));
    }
    rows
}

#[component]
fn MetadataSummary(page: Page) -> impl IntoView {
    let content = move || {
        page.window().version.track();
        let rows = page.read(|state| build_metadata_summary_rows(state.metadata.as_ref()));
        if rows.is_empty() {
            Either::Left(())
        } else {
            Either::Right(
                view! {
                    DescriptionList(
                        size = DescriptionSize::Sm,
                        align = DescriptionValueAlign::End,
                    ) {
                        {rows}
                    }
                }
                .into_view(),
            )
        }
    };
    view! { {content} }
}

#[component]
fn FactsList(page: Page) -> impl IntoView {
    let sections = move || {
        page.window().version.track();
        page.read(|state| {
            let dimensions = state.doc.as_ref().map(|doc| doc.output_dimensions());
            build_facts_sections(dimensions, state.metadata.as_ref())
        })
    };
    view! {
        column(class = "images-facts-sections") {
            {sections}
        }
    }
}

#[component]
fn ToolButton(page: Page, mode: ToolMode) -> impl IntoView {
    let toggled = Signal::derive_local(move || {
        page.window().version.track();
        page.read(|state| {
            state.tool.tool == mode
                && (!mode.requires_editing()
                    || state
                        .doc
                        .as_ref()
                        .is_some_and(DocumentState::supports_editing))
        })
    });
    let disabled = Signal::derive_local(move || {
        page.window().version.track();
        page.window().busy.track();
        page.window().load_state.track();
        !page.tool_enabled(mode)
    });
    view! {
        IconButton(
            attr:data-tool = mode.element_id(),
            icon = tool_icon(mode),
            label = Signal::derive_local(move || text(mode.label_key())),
            shortcut = tool_shortcut(mode),
            toggled = toggled,
            disabled = disabled,
            on:click = move |_| page.select_tool(mode),
        )
    }
}

#[component]
pub(super) fn InspectorPanel(page: Page) -> impl IntoView {
    // Keep the controls mounted while their values change. A new editing target closes
    // its predecessor's popovers and discards any uncommitted numeric entry.
    let target = Memo::new(move |_| {
        page.window().version.track();
        page.read(|state| {
            let doc = state.doc.as_ref()?;
            if !doc.supports_editing() {
                return None;
            }
            let selected_ids = || {
                doc.annotations
                    .iter()
                    .filter(|item| state.tool.selection.contains(item.id))
                    .map(|item| item.id)
                    .collect()
            };
            Some(match state.tool.style_target()? {
                StyleTarget::Tool => StyleScope::Tool(state.tool.tool),
                StyleTarget::Objects => StyleScope::Objects(selected_ids()),
                StyleTarget::TextDraft => StyleScope::TextDraft(selected_ids()),
                StyleTarget::Crop => StyleScope::Crop,
            })
        })
    });
    let editing_unsupported = Memo::new(move |_| {
        page.window().version.track();
        page.read(|state| state.doc.as_ref().is_some_and(|d| !d.supports_editing()))
    });
    let inspector_popovers = [
        page.popover_binding(ActivePopover::ColorSelector),
        page.popover_binding(ActivePopover::CustomSize(Dimension::Stroke)),
        page.popover_binding(ActivePopover::CustomSize(Dimension::Highlighter)),
        page.popover_binding(ActivePopover::CustomSize(Dimension::CornerRadius)),
        page.popover_binding(ActivePopover::CustomSize(Dimension::Marker)),
        page.popover_binding(ActivePopover::CustomSize(Dimension::Font)),
        page.popover_binding(ActivePopover::CustomSize(Dimension::Mosaic)),
        page.popover_binding(ActivePopover::CustomSize(Dimension::Blur)),
    ];
    let dismiss_inspector_popovers = move || {
        for popover in inspector_popovers {
            if popover.get_untracked() == Some(true) {
                popover.write(false);
            }
        }
    };
    let dismiss_on_target_change =
        RenderEffect::new(move |previous: Option<Option<StyleScope>>| {
            let current = target.get();
            if previous.is_some() && previous.as_ref() != Some(&current) {
                dismiss_inspector_popovers();
            }
            current
        });
    on_cleanup_local(move || {
        drop(dismiss_on_target_change);
        dismiss_inspector_popovers();
    });

    let selection_count = Memo::new(move |_| {
        page.window().version.track();
        page.read(|state| state.tool.selection.len())
    });
    let count_label = move || {
        gds::t!(
            "inspector-selection-count",
            count = selection_count.get() as i64
        )
    };
    let style_heading = Signal::derive_local(move || {
        let key = target
            .get()
            .as_ref()
            .map_or("inspector-tool-style", StyleScope::heading_key);
        text(key)
    });
    let styles = move || match target.get() {
        Some(scope) => Either::Left(
            view! {
                StyleControls(page = page, target = scope.target())
            }
            .into_view(),
        ),
        None => Either::Right(view! {
            text(class = "images-style-empty") {{move || text("inspector-style-empty")}}
        }),
    };
    let edit_metadata_disabled = Signal::derive_local(move || {
        page.window().version.track();
        page.window().busy.track();
        page.window().load_state.track();
        !page.enabled(Command::EditMetadata)
    });
    let strip_disabled = Signal::derive_local(move || {
        page.window().version.track();
        page.window().busy.track();
        page.window().load_state.track();
        !page.enabled(Command::Strip)
    });
    let primary_section = move || {
        if editing_unsupported.get() {
            Either::Left(view! { AnimationInspector(page = page) }.into_view())
        } else {
            Either::Right(view! {
                column(class = "images-editor-panel") {
                    column(class = "images-tool-sections") {
                        row(
                            class = "images-tool-section",
                            a11y:role = Role::Group,
                            a11y:label = move || text("tools-selection"),
                        ) {
                            ToolButton(page = page, mode = ToolMode::Pointer)
                            ToolButton(page = page, mode = ToolMode::Pan)
                            ToolButton(page = page, mode = ToolMode::Eyedropper)
                        }
                        row(
                            class = "images-tool-section",
                            a11y:role = Role::Group,
                            a11y:label = move || text("tools-image"),
                        ) {
                            {button(page, Command::Ccw)}
                            {button(page, Command::Cw)}
                            {button(page, Command::FlipH)}
                            {button(page, Command::FlipV)}
                            {button(page, Command::Resize)}
                            ToolButton(page = page, mode = ToolMode::Crop)
                            ToolButton(page = page, mode = ToolMode::Mosaic)
                            ToolButton(page = page, mode = ToolMode::Blur)
                            ToolButton(page = page, mode = ToolMode::Spotlight)
                        }
                        row(
                            class = "images-tool-section",
                            a11y:role = Role::Group,
                            a11y:label = move || text("tools-objects"),
                        ) {
                            ToolButton(page = page, mode = ToolMode::Arrow)
                            ToolButton(page = page, mode = ToolMode::Rect)
                            ToolButton(page = page, mode = ToolMode::Ellipse)
                            ToolButton(page = page, mode = ToolMode::Line)
                            ToolButton(page = page, mode = ToolMode::Brush)
                            ToolButton(page = page, mode = ToolMode::Highlighter)
                            ToolButton(page = page, mode = ToolMode::Text)
                            ToolButton(page = page, mode = ToolMode::Number)
                        }
                        row(
                            class = "images-tool-section images-object-actions",
                            a11y:role = Role::Group,
                            a11y:label = move || text("tools-object-actions"),
                        ) {
                            {button(page, Command::Duplicate)}
                            {button(page, Command::Forward)}
                            {button(page, Command::Backward)}
                            {button(page, Command::Delete)}
                            {move || {
                                (selection_count.get() > 0).then(|| {
                                    view! {
                                        text(
                                            class = "images-muted",
                                            a11y:role = Role::Label,
                                            a11y:label = count_label,
                                        ) {{count_label}}
                                    }
                                })
                            }}
                        }
                    }
                    column(class = "images-inspector-group images-style-panel") {
                        SectionHeading(label = style_heading)
                        scroll(class = "images-style-scroll") {
                            {styles}
                        }
                    }
                }
            })
        }
    };

    view! {
        box(class = "images-inspector", style:width = format!("{WIDTH}px")) {
            scroll(class = "images-inspector-scroll") {
                column(class = "images-inspector-inner") {
                    {primary_section}
                    column(class = "images-inspector-group") {
                        SectionHeading(label = Signal::derive_local(|| text("inspector-properties")))
                        FactsList(page = page)
                    }
                    column(class = "images-inspector-group") {
                        SectionHeading(label = Signal::derive_local(|| text("inspector-metadata")))
                        MetadataSummary(page = page)
                        column(class = "images-metadata-actions") {
                            Button(
                                size = ButtonSize::Sm,
                                variant = ButtonVariant::Outline,
                                icon = IconName::Pencil,
                                disabled = edit_metadata_disabled,
                                attr:data-testid = "inspector-edit-metadata",
                                on:click = move |_| page.action(Command::EditMetadata),
                            ) {{move || text("inspector-edit-metadata")}}
                            Button(
                                size = ButtonSize::Sm,
                                variant = ButtonVariant::Outline,
                                icon = IconName::Shield,
                                disabled = strip_disabled,
                                on:click = move |_| page.action(Command::Strip),
                            ) {{move || text("inspector-strip-privacy")}}
                        }
                    }
                }
            }
        }
    }
}
