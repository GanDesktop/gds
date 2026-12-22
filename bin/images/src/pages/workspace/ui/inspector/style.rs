//! One style editor for the active tool or selected annotations.

use std::collections::HashMap;

use gds::{
    i18n::{text, text_untracked},
    service::image::PixelRect,
    ui::{
        AnchoredPopoverProps, ColorSwatchGroupProps, ColorSwatchOption, IconButtonProps, IconName,
        IconProps, RgbColor, ToggleGroupProps, ToggleGroupSelection, ToggleOption,
        field::{InputFieldProps, SearchChoiceButtonProps},
    },
};
use zgui::{prelude::*, reactive::RenderEffect};
use zgui_ui_primitives::{Align, Binding, Placement, Side};

use super::super::{ActivePopover, Page};
use crate::{
    entities::document::RgbaColor,
    features::edit_canvas::{
        ActiveInteraction, BLUR_RADIUS_RANGE, CORNER_RADIUS_RANGE, CropAspect, FONT_SIZE_RANGE,
        HIGHLIGHTER_WIDTH_RANGE, MARKER_DIAMETER_RANGE, MOSAIC_BLOCK_SIZE_RANGE, PropertyValue,
        STROKE_WIDTH_RANGE, ShapeFillMode, SpotlightShape, StrokeStyle, StyleApplyOutcome,
        StyleTarget, TextBackdrop, ToolMode, ToolSettings,
    },
};

const SIZE_EPSILON: f32 = 1e-3;
const PRESET_LABEL_KEYS: [&str; 3] = ["size-small", "size-medium", "size-large"];
const SPOTLIGHT_DIM_PRESETS: [(u8, &str); 3] = [
    (96, "style-dim-light"),
    (140, "style-dim-medium"),
    (192, "style-dim-dark"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::pages::workspace::ui) enum Dimension {
    Stroke,
    Highlighter,
    CornerRadius,
    Marker,
    Font,
    Mosaic,
    Blur,
}

#[derive(Clone, Copy, PartialEq)]
struct CustomSize {
    value: f32,
    selected: bool,
}

#[derive(Default)]
pub(in crate::pages::workspace::ui) struct CustomSizes(
    HashMap<(StyleTarget, Dimension), CustomSize>,
);

#[derive(Clone, Copy)]
struct SizeBounds {
    min: f32,
    max: f32,
    integer_only: bool,
}

impl SizeBounds {
    fn parse(self, input: &str) -> Option<f32> {
        input.trim().parse::<f32>().ok().filter(|value| {
            (self.min..=self.max).contains(value) && (!self.integer_only || value.fract() == 0.0)
        })
    }
}

fn approx_eq(a: f32, b: f32) -> bool {
    (a - b).abs() < SIZE_EPSILON
}

fn format_editable_size(value: f32) -> String {
    let rounded = value.round();
    if approx_eq(value, rounded) {
        return format!("{}", rounded as i64);
    }
    let formatted = format!("{value:.3}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

impl Dimension {
    const ALL: [Self; 7] = [
        Self::Stroke,
        Self::Highlighter,
        Self::CornerRadius,
        Self::Marker,
        Self::Font,
        Self::Mosaic,
        Self::Blur,
    ];

    fn default_size(self) -> f32 {
        let settings = ToolSettings::default();
        match self {
            Self::Stroke => settings.stroke_width,
            Self::Highlighter => settings.highlighter_width,
            Self::CornerRadius => settings.corner_radius,
            Self::Marker => settings.marker_diameter,
            Self::Font => settings.font_size,
            Self::Mosaic => settings.mosaic_block_size as f32,
            Self::Blur => settings.blur_radius as f32,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Stroke => "inspector-style-stroke",
            Self::Highlighter => "inspector-style-highlighter",
            Self::CornerRadius => "inspector-style-corner-radius",
            Self::Marker => "inspector-style-marker-diameter",
            Self::Font => "inspector-style-font-size",
            Self::Mosaic => "inspector-style-mosaic",
            Self::Blur => "inspector-style-blur",
        }
    }

    fn presets(self) -> [u32; 3] {
        match self {
            Self::Stroke => [2, 3, 6],
            Self::Highlighter => [14, 22, 36],
            Self::CornerRadius => [0, 6, 14],
            Self::Marker => [24, 32, 48],
            Self::Font => [14, 20, 30],
            Self::Mosaic => [8, 14, 22],
            Self::Blur => [4, 8, 14],
        }
    }

    fn bounds(self) -> SizeBounds {
        match self {
            Self::Stroke => SizeBounds {
                min: *STROKE_WIDTH_RANGE.start(),
                max: *STROKE_WIDTH_RANGE.end(),
                integer_only: false,
            },
            Self::Highlighter => SizeBounds {
                min: *HIGHLIGHTER_WIDTH_RANGE.start(),
                max: *HIGHLIGHTER_WIDTH_RANGE.end(),
                integer_only: false,
            },
            Self::CornerRadius => SizeBounds {
                min: *CORNER_RADIUS_RANGE.start(),
                max: *CORNER_RADIUS_RANGE.end(),
                integer_only: true,
            },
            Self::Marker => SizeBounds {
                min: *MARKER_DIAMETER_RANGE.start(),
                max: *MARKER_DIAMETER_RANGE.end(),
                integer_only: false,
            },
            Self::Font => SizeBounds {
                min: *FONT_SIZE_RANGE.start(),
                max: *FONT_SIZE_RANGE.end(),
                integer_only: false,
            },
            Self::Mosaic => SizeBounds {
                min: *MOSAIC_BLOCK_SIZE_RANGE.start() as f32,
                max: *MOSAIC_BLOCK_SIZE_RANGE.end() as f32,
                integer_only: true,
            },
            Self::Blur => SizeBounds {
                min: *BLUR_RADIUS_RANGE.start() as f32,
                max: *BLUR_RADIUS_RANGE.end() as f32,
                integer_only: true,
            },
        }
    }

    fn apply(self, page: Page, value: f32) {
        if page.window().busy.get_untracked() {
            return;
        }
        let outcome = page.change(|state| {
            let doc = state.doc.as_mut();
            let history = &mut state.history;
            match self {
                Self::Stroke => state.tool.apply_stroke_width(value, doc, history),
                Self::Highlighter => state.tool.apply_highlighter_width(value, doc, history),
                Self::CornerRadius => state.tool.apply_corner_radius(value, doc, history),
                Self::Font => state.tool.apply_font_size(value, doc, history),
                Self::Marker => state.tool.apply_marker_diameter(value, doc, history),
                Self::Mosaic => {
                    state
                        .tool
                        .apply_mosaic_block_size(value.round() as u32, doc, history)
                }
                Self::Blur => state
                    .tool
                    .apply_blur_radius(value.round() as u32, doc, history),
            }
        });
        if outcome != StyleApplyOutcome::None {
            page.render();
        }
        page.changed();
    }
}

fn pixels(value: PropertyValue<u32>) -> PropertyValue<f32> {
    match value {
        PropertyValue::Uniform(size) => PropertyValue::Uniform(size as f32),
        PropertyValue::Mixed => PropertyValue::Mixed,
        PropertyValue::Unsupported => PropertyValue::Unsupported,
    }
}

#[derive(Clone, PartialEq)]
struct Values {
    family: PropertyValue<String>,
    color: PropertyValue<RgbaColor>,
    stroke: PropertyValue<f32>,
    highlighter: PropertyValue<f32>,
    corner_radius: PropertyValue<f32>,
    fill_mode: PropertyValue<ShapeFillMode>,
    stroke_style: PropertyValue<StrokeStyle>,
    marker: PropertyValue<f32>,
    marker_number: PropertyValue<u32>,
    marker_number_custom: bool,
    font: PropertyValue<f32>,
    text_backdrop: PropertyValue<TextBackdrop>,
    mosaic: PropertyValue<f32>,
    blur: PropertyValue<f32>,
    spotlight_shape: PropertyValue<SpotlightShape>,
    spotlight_opacity: PropertyValue<u8>,
}

impl Values {
    fn read(page: Page) -> Self {
        use PropertyValue::{Uniform, Unsupported};
        use ToolMode::*;

        page.read(|state| {
            if let ActiveInteraction::EditingText(draft) = &state.tool.interaction {
                return Self {
                    family: Uniform(draft.family.clone()),
                    color: Uniform(draft.color),
                    font: Uniform(draft.font_size),
                    text_backdrop: Uniform(draft.backdrop),
                    stroke: Unsupported,
                    highlighter: Unsupported,
                    corner_radius: Unsupported,
                    fill_mode: Unsupported,
                    stroke_style: Unsupported,
                    marker: Unsupported,
                    marker_number: Unsupported,
                    marker_number_custom: false,
                    mosaic: Unsupported,
                    blur: Unsupported,
                    spotlight_shape: Unsupported,
                    spotlight_opacity: Unsupported,
                };
            }
            if state.tool.style_target() == Some(StyleTarget::Objects)
                && let Some(selection) = state.doc.as_ref().and_then(|doc| {
                    let items =
                        if matches!(state.tool.interaction, ActiveInteraction::Resizing { .. }) {
                            page.window().paint.track();
                            state.preview_objects.as_deref().unwrap_or(&doc.annotations)
                        } else {
                            &doc.annotations
                        };
                    state.tool.selection_style_summary(items)
                })
            {
                return Self {
                    family: selection.font_family,
                    color: selection.color,
                    stroke: selection.stroke_width,
                    highlighter: selection.highlighter_width,
                    corner_radius: selection.corner_radius,
                    fill_mode: selection.shape_fill_mode,
                    stroke_style: selection.stroke_style,
                    marker: selection.marker_diameter,
                    marker_number: selection.marker_number,
                    marker_number_custom: false,
                    font: selection.font_size,
                    text_backdrop: selection.text_backdrop,
                    mosaic: pixels(selection.mosaic_block_size),
                    blur: pixels(selection.blur_radius),
                    spotlight_shape: selection.spotlight_shape,
                    spotlight_opacity: selection.spotlight_opacity,
                };
            }
            let tool = state.tool.tool;
            let settings = &state.tool.settings;
            let is_shape = matches!(tool, Rect | Ellipse | Arrow | Line | Brush);
            let next_num = state
                .doc
                .as_ref()
                .map_or(1, |doc| state.tool.effective_next_number(doc));
            Self {
                family: if tool == Text {
                    Uniform(settings.font_family.clone())
                } else {
                    Unsupported
                },
                color: if is_shape || matches!(tool, Highlighter | Text | Number) {
                    Uniform(settings.color)
                } else {
                    Unsupported
                },
                marker: if tool == Number {
                    Uniform(settings.marker_diameter)
                } else {
                    Unsupported
                },
                marker_number: if tool == Number {
                    Uniform(next_num)
                } else {
                    Unsupported
                },
                marker_number_custom: tool == Number && state.tool.next_number_override.is_some(),
                stroke: if is_shape
                    && !(matches!(tool, Rect | Ellipse)
                        && settings.shape_fill_mode == ShapeFillMode::Solid)
                {
                    Uniform(settings.stroke_width)
                } else {
                    Unsupported
                },
                highlighter: if tool == Highlighter {
                    Uniform(settings.highlighter_width)
                } else {
                    Unsupported
                },
                corner_radius: if tool == Rect
                    || (tool == Spotlight && settings.spotlight_shape == SpotlightShape::Rect)
                {
                    Uniform(settings.corner_radius)
                } else {
                    Unsupported
                },
                fill_mode: if matches!(tool, Rect | Ellipse) {
                    Uniform(settings.shape_fill_mode)
                } else {
                    Unsupported
                },
                stroke_style: if matches!(tool, Arrow | Line)
                    || (matches!(tool, Rect | Ellipse)
                        && settings.shape_fill_mode != ShapeFillMode::Solid)
                {
                    Uniform(settings.stroke_style)
                } else {
                    Unsupported
                },
                font: if tool == Text {
                    Uniform(settings.font_size)
                } else {
                    Unsupported
                },
                text_backdrop: if tool == Text {
                    Uniform(settings.text_backdrop)
                } else {
                    Unsupported
                },
                mosaic: if tool == Mosaic {
                    Uniform(settings.mosaic_block_size as f32)
                } else {
                    Unsupported
                },
                blur: if tool == Blur {
                    Uniform(settings.blur_radius as f32)
                } else {
                    Unsupported
                },
                spotlight_shape: if tool == Spotlight {
                    Uniform(settings.spotlight_shape)
                } else {
                    Unsupported
                },
                spotlight_opacity: if tool == Spotlight {
                    Uniform(settings.spotlight_opacity)
                } else {
                    Unsupported
                },
            }
        })
    }

    fn size(&self, dimension: Dimension) -> PropertyValue<f32> {
        match dimension {
            Dimension::Stroke => self.stroke,
            Dimension::Highlighter => self.highlighter,
            Dimension::CornerRadius => self.corner_radius,
            Dimension::Marker => self.marker,
            Dimension::Font => self.font,
            Dimension::Mosaic => self.mosaic,
            Dimension::Blur => self.blur,
        }
    }
}

#[component]
fn SizeRow(
    page: Page,
    target: StyleTarget,
    dimension: Dimension,
    values: Memo<Values>,
) -> impl IntoView {
    let current = Memo::new(move |_| values.get().size(dimension));
    let key = dimension.key();
    let presets = dimension.presets();
    let bounds = dimension.bounds();
    let memory = page.window().custom_sizes;
    let slot = (
        match target {
            StyleTarget::TextDraft => StyleTarget::Objects,
            other => other,
        },
        dimension,
    );
    let initial = CustomSize {
        value: dimension.default_size(),
        selected: false,
    };
    let saved =
        Memo::new(move |_| memory.with(|sizes| sizes.0.get(&slot).copied().unwrap_or(initial)));
    let remember = move |value, selected| {
        memory.update(|sizes| {
            sizes.0.insert(slot, CustomSize { value, selected });
        });
    };
    let is_preset = move |value| {
        presets
            .iter()
            .any(|&preset| approx_eq(preset as f32, value))
    };
    let custom_value = Memo::new(move |_| match current.get() {
        PropertyValue::Uniform(value) if !is_preset(value) => value,
        _ => saved.get().value,
    });
    let custom_selected = move || {
        matches!(
            current.get(),
            PropertyValue::Uniform(value)
                if !is_preset(value)
                    || (saved.get().selected && approx_eq(saved.get().value, value))
        )
    };
    let display = move || format!("{} px", custom_value.get().round() as i64);
    let open = page.popover_binding(ActivePopover::CustomSize(dimension));
    let is_open = move || open.get().unwrap_or(false);
    let draft = RwSignal::new_local(String::new());
    let anchor = NodeRef::new();
    let input = NodeRef::new();
    let focus = RenderEffect::new(move |previous: Option<bool>| {
        let editing = open.get().unwrap_or(false) && input.get().is_some();
        if editing && previous != Some(true) {
            input.focus();
            input.select_all();
        }
        editing
    });
    on_cleanup_local(move || drop(focus));

    let valid = Memo::new(move |_| bounds.parse(&draft.get()));
    let commit = move || {
        if let Some(value) = valid.get_untracked() {
            remember(value, true);
            dimension.apply(page, value);
            open.write(false);
        }
    };
    let trigger = move || {
        let currently_open = open.get_untracked().unwrap_or(false);
        if !currently_open {
            draft.set(format_editable_size(custom_value.get_untracked()));
        }
        open.write(!currently_open);
    };
    let popup = view! {
        AnchoredPopover(
            anchor = anchor,
            open = open,
            placement = Placement::new(Side::Left, Align::Start),
            label = Signal::derive_local(move || text(key)),
            class = "images-size-popover",
        ) {
            text(class = "images-heading") {{move || text(key)}}
            row(class = "images-size-input") {
                InputField(
                    compact = true,
                    node_ref = input,
                    label = Signal::derive_local(move || text(key)),
                    value = Binding::from(draft),
                    placeholder = format!("{}–{}", bounds.min, bounds.max),
                    invalid = Signal::derive_local(move || {
                        !draft.get().is_empty() && valid.get().is_none()
                    }),
                    on:key_down = move |event| {
                        if event.key == Key::Named(NamedKey::Enter) {
                            commit();
                            event.prevent_default();
                            event.stop_propagation();
                        }
                    },
                )
                IconButton(
                    icon = IconName::Check,
                    label = Signal::derive_local(|| text("dialog-confirm")),
                    disabled = Signal::derive_local(move || valid.get().is_none()),
                    on:click = move |_| commit(),
                )
            }
            text(class = "images-muted") {{format!("{}–{} px", bounds.min, bounds.max)}}
        }
    };
    let preset_buttons: Vec<_> = presets
        .into_iter()
        .zip(PRESET_LABEL_KEYS)
        .map(|(preset, size_key)| {
            let selected = move || {
                !custom_selected()
                    && matches!(
                        current.get(),
                        PropertyValue::Uniform(value) if approx_eq(value, preset as f32)
                    )
            };
            view! {
                control(
                    class = "images-chip",
                    class:images-chip-selected = selected,
                    tabindex = Focus::Sequential,
                    a11y:role = Role::Button,
                    a11y:toggled_on = selected,
                    a11y:label = move || format!("{} {preset}", text(key)),
                    on:click = move |_| {
                        open.write(false);
                        remember(custom_value.get_untracked(), false);
                        dimension.apply(page, preset as f32);
                    },
                ) {{move || text(size_key)}}
            }
        })
        .collect();

    on_cleanup_local(move || {
        let active = page.window().active_popover;
        if active.get_untracked() == ActivePopover::CustomSize(dimension) {
            active.set(ActivePopover::None);
        }
    });

    view! {
        row(class = "images-field-row") {
            text(
                class = "images-field-label",
                a11y:role = Role::Label,
                a11y:label = move || text(key),
            ) {{move || text(key)}}
            row(class = "images-style-options") {
                {move || {
                    (current.get() == PropertyValue::Mixed).then(|| {
                        view! {
                            text(a11y:label = move || text("inspector-mixed")) {"—"}
                        }
                    })
                }}
                {preset_buttons}
                control(
                    node_ref = anchor,
                    class = "images-chip images-custom-size",
                    class:images-chip-selected = custom_selected,
                    a11y:toggled_on = custom_selected,
                    tabindex = Focus::Sequential,
                    a11y:role = Role::Button,
                    a11y:label = move || format!("{} · {}", text(key), text("size-custom")),
                    a11y:description = display,
                    a11y:expanded = is_open,
                    on:click = move |_| trigger(),
                ) {
                    text {{display}}
                    Icon(name = IconName::ChevronDown, size = 10.0, a11y:hidden = true)
                }
            }
            {popup}
        }
    }
}

#[component]
fn CropControls(page: Page) -> impl IntoView {
    let x_text = RwSignal::new_local(String::new());
    let y_text = RwSignal::new_local(String::new());
    let w_text = RwSignal::new_local(String::new());
    let h_text = RwSignal::new_local(String::new());
    let x_node = NodeRef::new();
    let y_node = NodeRef::new();
    let w_node = NodeRef::new();
    let h_node = NodeRef::new();

    let current_crop_rect = move || {
        page.read(|s| {
            let doc = s.doc.as_ref()?;
            let (ow, oh) = doc.output_dimensions();
            Some(s.tool.staged_crop.unwrap_or(PixelRect {
                x: 0,
                y: 0,
                width: ow,
                height: oh,
            }))
        })
    };
    let write_rect_inputs = move |r: PixelRect| {
        x_text.set(r.x.to_string());
        y_text.set(r.y.to_string());
        w_text.set(r.width.to_string());
        h_text.set(r.height.to_string());
    };

    let sync_from_state = RenderEffect::new(move |prev: Option<Option<PixelRect>>| {
        page.window().version.track();
        let rect = current_crop_rect();
        if prev != Some(rect)
            && let Some(r) = rect
        {
            write_rect_inputs(r);
        }
        rect
    });
    on_cleanup_local(move || drop(sync_from_state));

    let parsed_rect = Memo::new(move |_| {
        let x = x_text.get().trim().parse::<u32>().ok()?;
        let y = y_text.get().trim().parse::<u32>().ok()?;
        let width = w_text
            .get()
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|&v| v >= 2)?;
        let height = h_text
            .get()
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|&v| v >= 2)?;
        Some(PixelRect {
            x,
            y,
            width,
            height,
        })
    });
    let apply_disabled =
        Signal::derive_local(move || page.window().busy.get() || parsed_rect.get().is_none());

    let apply_exact = move || {
        if page.window().busy.get_untracked() {
            return;
        }
        let Some(rect) = parsed_rect.get_untracked() else {
            return;
        };
        let (changed, effective) = page.change(|s| {
            let Some(doc) = s.doc.as_ref() else {
                return (false, None);
            };
            let (ow, oh) = doc.output_dimensions();
            let changed = s.tool.set_staged_crop(rect, ow, oh);
            let effective = s.tool.staged_crop.unwrap_or(PixelRect {
                x: 0,
                y: 0,
                width: ow,
                height: oh,
            });
            (changed, Some(effective))
        });
        if let Some(r) = effective {
            write_rect_inputs(r);
        }
        if changed {
            page.changed();
            page.repaint();
        }
    };

    let make_dim_input = |signal: RwSignal<String, LocalStorage>,
                          node: NodeRef,
                          min_value: u32,
                          label: &'static str| {
        let binding = Binding::controlled(
            Signal::derive_local(move || signal.get()),
            move |next: String| signal.set(next),
        );
        let invalid = Signal::derive_local(move || {
            signal
                .get()
                .trim()
                .parse::<u32>()
                .ok()
                .is_none_or(|v| v < min_value)
        });
        view! {
            row(class = "images-crop-dim-item") {
                text(class = "images-field-label") { {label} }
                InputField(
                    node_ref = node,
                    value = binding,
                    compact = true,
                    invalid = invalid,
                    label = Signal::stored_local(label.to_owned()),
                    on:key_down = move |ev: &mut EventCx<'_, zgui::view::events::KeyDown>| {
                        if ev.key == zgui::vocab::Key::Named(zgui::vocab::NamedKey::Enter) {
                            apply_exact();
                            ev.prevent_default();
                            ev.stop_propagation();
                        }
                    },
                )
            }
        }
    };

    let active_aspect = Memo::new(move |_| {
        page.window().version.track();
        page.read(|s| s.tool.settings.crop_aspect)
    });
    let aspect_options = Signal::derive_local(|| {
        CropAspect::ALL
            .into_iter()
            .map(|aspect| ToggleOption::new(aspect.label_key(), text(aspect.label_key())))
            .collect::<Vec<_>>()
    });
    let aspect_values = Binding::controlled(
        Signal::derive_local(move || vec![active_aspect.get().label_key().to_owned()]),
        move |next: Vec<String>| {
            let Some(picked_key) = next.first() else {
                return;
            };
            let Some(aspect) = CropAspect::ALL
                .into_iter()
                .find(|candidate| candidate.label_key() == picked_key)
            else {
                return;
            };
            if page.window().busy.get_untracked() {
                return;
            }
            let changed = page.change(|s| {
                let Some(doc) = s.doc.as_ref() else {
                    return false;
                };
                let (ow, oh) = doc.output_dimensions();
                s.tool.set_crop_aspect(aspect, ow, oh)
            });
            if changed {
                page.changed();
                page.repaint();
            }
        },
    );

    view! {
        column(class = "images-fields") {
            text(
                class = "images-field-label",
                a11y:role = Role::Label,
                a11y:label = move || text("crop-aspect-label"),
            ) { {move || text("crop-aspect-label")} }
            ToggleGroup(
                values = aspect_values,
                options = aspect_options,
                selection = ToggleGroupSelection::Single,
                compact = true,
                disallow_empty = true,
                label = text_untracked("crop-aspect-label"),
                class = "images-crop-ratios",
            )
            column(class = "images-crop-grid") {
                row(class = "images-crop-grid-row") {
                    {make_dim_input(x_text, x_node, 0, "X")}
                    {make_dim_input(y_text, y_node, 0, "Y")}
                }
                row(class = "images-crop-grid-row") {
                    {make_dim_input(w_text, w_node, 2, "W")}
                    {make_dim_input(h_text, h_node, 2, "H")}
                }
            }
            row(class = "images-crop-panel-actions") {
                IconButton(
                    icon = IconName::Check,
                    disabled = apply_disabled,
                    label = Signal::derive_local(|| text("crop-set-region")),
                    on:click = move |_| apply_exact(),
                )
            }
        }
    }
}

fn apply_style_outcome(page: Page, outcome: StyleApplyOutcome) {
    if outcome != StyleApplyOutcome::None {
        page.render();
    }
    page.changed();
}

fn choice_row<T: Copy + PartialEq + Send + Sync + 'static>(
    heading_key: &'static str,
    options: &'static [(T, &'static str)],
    current: Memo<PropertyValue<T>>,
    on_pick: impl Fn(T) + Copy + 'static,
) -> AnyView {
    let toggle_options = Signal::derive_local(move || {
        options
            .iter()
            .map(|&(_, label_key)| ToggleOption::new(label_key, text(label_key)))
            .collect::<Vec<_>>()
    });
    let toggle_values = Binding::controlled(
        Signal::derive_local(move || match current.get() {
            PropertyValue::Uniform(active) => options
                .iter()
                .find(|&&(val, _)| val == active)
                .map(|&(_, label_key)| vec![label_key.to_owned()])
                .unwrap_or_default(),
            PropertyValue::Mixed | PropertyValue::Unsupported => Vec::new(),
        }),
        move |next: Vec<String>| {
            if let Some(picked_key) = next.first()
                && let Some(&(val, _)) = options
                    .iter()
                    .find(|&&(_, label_key)| label_key == picked_key)
            {
                on_pick(val);
            }
        },
    );
    AnyView::new(view! {
        row(class = "images-field-row") {
            text(
                class = "images-field-label",
                a11y:role = Role::Label,
                a11y:label = move || text(heading_key),
            ) {{move || text(heading_key)}}
            row(class = "images-style-options") {
                {move || {
                    (current.get() == PropertyValue::Mixed).then(|| {
                        view! {
                            text(a11y:label = move || text("inspector-mixed")) {"—"}
                        }
                    })
                }}
                ToggleGroup(
                    values = toggle_values,
                    options = toggle_options,
                    selection = ToggleGroupSelection::Single,
                    compact = true,
                    disallow_empty = true,
                    label = text_untracked(heading_key),
                )
            }
        }
    })
}

const FILL_OPTIONS: [(ShapeFillMode, &str); 3] = [
    (ShapeFillMode::Outline, ShapeFillMode::Outline.label_key()),
    (
        ShapeFillMode::Translucent,
        ShapeFillMode::Translucent.label_key(),
    ),
    (ShapeFillMode::Solid, ShapeFillMode::Solid.label_key()),
];

const STROKE_STYLE_OPTIONS: [(StrokeStyle, &str); 3] = [
    (StrokeStyle::Solid, "style-stroke-solid"),
    (StrokeStyle::Dashed, "style-stroke-dashed"),
    (StrokeStyle::Dotted, "style-stroke-dotted"),
];

const TEXT_BACKDROP_OPTIONS: [(TextBackdrop, &str); 3] = [
    (TextBackdrop::Plain, TextBackdrop::Plain.label_key()),
    (TextBackdrop::Pill, TextBackdrop::Pill.label_key()),
    (TextBackdrop::Outline, TextBackdrop::Outline.label_key()),
];

const SPOTLIGHT_SHAPE_OPTIONS: [(SpotlightShape, &str); 2] = [
    (SpotlightShape::Rect, "style-spotlight-rect"),
    (SpotlightShape::Ellipse, "style-spotlight-ellipse"),
];

#[component]
fn NumberStepperRow(page: Page, target: StyleTarget, values: Memo<Values>) -> impl IntoView {
    let label_key = if target == StyleTarget::Tool {
        "inspector-style-next-number"
    } else {
        "inspector-style-number"
    };
    let step = move |delta: i32| {
        if page.window().busy.get_untracked() {
            return;
        }
        let current = match values.get_untracked().marker_number {
            PropertyValue::Uniform(n) => n,
            _ => 1,
        };
        let next = current.saturating_add_signed(delta).clamp(1, 999);
        if target == StyleTarget::Tool {
            let changed = page.change(|s| s.tool.set_next_number(Some(next)));
            if changed {
                page.changed();
            }
        } else {
            let outcome = page.change(|s| {
                s.tool
                    .apply_marker_number(next, s.doc.as_mut(), &mut s.history)
            });
            apply_style_outcome(page, outcome);
        }
    };
    let reset = move || {
        if page.window().busy.get_untracked() {
            return;
        }
        if page.change(|s| s.tool.set_next_number(None)) {
            page.changed();
        }
    };
    let display = move || match values.get().marker_number {
        PropertyValue::Uniform(n) => n.to_string(),
        PropertyValue::Mixed => "—".to_owned(),
        PropertyValue::Unsupported => String::new(),
    };
    let show_reset =
        Memo::new(move |_| target == StyleTarget::Tool && values.get().marker_number_custom);

    view! {
        row(class = "images-field-row") {
            text(
                class = "images-field-label",
                a11y:role = Role::Label,
                a11y:label = move || text(label_key),
            ) {{move || text(label_key)}}
            row(class = "images-style-options") {
                control(
                    class = "images-chip",
                    tabindex = Focus::Sequential,
                    a11y:role = Role::Button,
                    a11y:label = move || text("inspector-number-dec"),
                    on:click = move |_| step(-1),
                ) { text {"−"} }
                text(class = "images-value") {{display}}
                control(
                    class = "images-chip",
                    tabindex = Focus::Sequential,
                    a11y:role = Role::Button,
                    a11y:label = move || text("inspector-number-inc"),
                    on:click = move |_| step(1),
                ) { text {"+"} }
                {move || {
                    show_reset.get().then(|| {
                        view! {
                            control(
                                class = "images-chip",
                                tabindex = Focus::Sequential,
                                a11y:role = Role::Button,
                                a11y:label = move || text("inspector-number-reset"),
                                on:click = move |_| reset(),
                            ) {
                                Icon(name = IconName::RotateCcw, size = 11.0, a11y:hidden = true)
                            }
                        }
                    })
                }}
            }
        }
    }
}

fn palette_swatches() -> Vec<ColorSwatchOption> {
    RgbaColor::PALETTE
        .into_iter()
        .map(|c| {
            let rgb = RgbColor::new(c.r, c.g, c.b);
            ColorSwatchOption::new(rgb, rgb.to_hex())
        })
        .collect()
}

#[component]
pub(super) fn StyleControls(page: Page, target: StyleTarget) -> impl IntoView {
    if target == StyleTarget::Crop {
        return AnyView::new(view! { CropControls(page = page) });
    }
    let values = Memo::new(move |_| {
        page.window().version.track();
        Values::read(page)
    });
    let initial = values.get_untracked();
    let color_value = Signal::derive_local(move || match values.get().color {
        PropertyValue::Uniform(value) => Some(value),
        _ => None,
    });
    let color_binding = Binding::controlled(
        Signal::derive_local(move || {
            color_value.get().map_or(
                RgbColor::new(RgbaColor::RED.r, RgbaColor::RED.g, RgbaColor::RED.b),
                |c| RgbColor::new(c.r, c.g, c.b),
            )
        }),
        move |next: RgbColor| {
            if page.window().busy.get_untracked() {
                return;
            }
            let outcome = page.change(|state| {
                state.tool.apply_color(
                    RgbaColor::rgb(next.r, next.g, next.b),
                    state.doc.as_mut(),
                    &mut state.history,
                )
            });
            apply_style_outcome(page, outcome);
        },
    );
    let font_family = Binding::controlled(
        Signal::derive_local(move || match values.get().family {
            PropertyValue::Uniform(name) => name,
            _ => String::new(),
        }),
        move |name: String| {
            if name.is_empty() || page.window().busy.get_untracked() {
                return;
            }
            let outcome = page.change(|state| {
                state
                    .tool
                    .apply_font_family(name, state.doc.as_mut(), &mut state.history)
            });
            apply_style_outcome(page, outcome);
        },
    );
    let font_options = page.window().fonts;
    let show_color = initial.color != PropertyValue::Unsupported;
    let show_family = initial.family != PropertyValue::Unsupported;
    let show_fill = initial.fill_mode != PropertyValue::Unsupported;
    let show_text_backdrop = initial.text_backdrop != PropertyValue::Unsupported;
    let show_spotlight_shape = initial.spotlight_shape != PropertyValue::Unsupported;
    let show_spotlight_opacity = initial.spotlight_opacity != PropertyValue::Unsupported;
    let show_marker_number = initial.marker_number != PropertyValue::Unsupported;
    let show_stroke_width = Memo::new(move |_| values.get().stroke != PropertyValue::Unsupported);
    let show_stroke_style =
        Memo::new(move |_| values.get().stroke_style != PropertyValue::Unsupported);
    let show_corner_radius =
        Memo::new(move |_| values.get().corner_radius != PropertyValue::Unsupported);

    let size_rows: Vec<_> = Dimension::ALL
        .into_iter()
        .filter(|&d| {
            !matches!(d, Dimension::Stroke | Dimension::CornerRadius)
                && initial.size(d) != PropertyValue::Unsupported
        })
        .map(|dimension| {
            view! {
                SizeRow(
                    page = page,
                    target = target,
                    dimension = dimension,
                    values = values,
                )
            }
            .into_view()
        })
        .collect();

    fn style_choice_row<T: Copy + PartialEq + Send + Sync + 'static>(
        page: Page,
        values: Memo<Values>,
        heading_key: &'static str,
        options: &'static [(T, &'static str)],
        project: fn(&Values) -> PropertyValue<T>,
        apply: fn(
            &mut crate::features::edit_canvas::ToolFsm,
            T,
            Option<&mut crate::entities::document::DocumentState>,
            &mut crate::features::edit_canvas::EditHistory,
        ) -> StyleApplyOutcome,
    ) -> AnyView {
        let current = Memo::new(move |_| values.with(project));
        choice_row(heading_key, options, current, move |value| {
            if page.window().busy.get_untracked() {
                return;
            }
            let outcome =
                page.change(|s| apply(&mut s.tool, value, s.doc.as_mut(), &mut s.history));
            apply_style_outcome(page, outcome);
        })
    }

    let fill_row = show_fill.then(|| {
        style_choice_row(
            page,
            values,
            "inspector-style-fill",
            &FILL_OPTIONS,
            |v| v.fill_mode,
            crate::features::edit_canvas::ToolFsm::apply_shape_fill_mode,
        )
    });
    let text_backdrop_row = show_text_backdrop.then(|| {
        style_choice_row(
            page,
            values,
            "inspector-style-backdrop",
            &TEXT_BACKDROP_OPTIONS,
            |v| v.text_backdrop,
            crate::features::edit_canvas::ToolFsm::apply_text_backdrop,
        )
    });
    let spotlight_shape_row = show_spotlight_shape.then(|| {
        style_choice_row(
            page,
            values,
            "inspector-style-spotlight-shape",
            &SPOTLIGHT_SHAPE_OPTIONS,
            |v| v.spotlight_shape,
            crate::features::edit_canvas::ToolFsm::apply_spotlight_shape,
        )
    });
    let spotlight_dim_row = show_spotlight_opacity.then(|| {
        style_choice_row(
            page,
            values,
            "inspector-style-spotlight-dim",
            &SPOTLIGHT_DIM_PRESETS,
            |v| v.spotlight_opacity,
            crate::features::edit_canvas::ToolFsm::apply_spotlight_opacity,
        )
    });

    AnyView::new(view! {
        column(class = "images-fields") {
            {show_color.then(|| {
                view! {
                    row(class = "images-field-row") {
                        text(
                            class = "images-field-label",
                            a11y:role = Role::Label,
                            a11y:label = move || text("inspector-style-color"),
                        ) {{move || text("inspector-style-color")}}
                        ColorSwatchGroup(
                            compact = true,
                            allow_custom = true,
                            commit_on_release = true,
                            value = color_binding,
                            swatches = Signal::stored_local(palette_swatches()),
                            mixed = Signal::derive_local(move || color_value.get().is_none()),
                            open = page.popover_binding(ActivePopover::ColorSelector),
                            placement = Signal::stored_local(Placement::new(Side::Left, Align::Start)),
                            custom_label = Signal::derive_local(|| text("color-choose")),
                            mixed_label = Signal::derive_local(|| text("inspector-mixed")),
                        )
                    }
                }
                .into_view()
            })}
            {show_family.then(|| {
                view! {
                    row(class = "images-field-row") {
                        text(
                            class = "images-field-label",
                            a11y:role = Role::Label,
                            a11y:label = move || text("annotation-font"),
                        ) {{move || text("annotation-font")}}
                        SearchChoiceButton(
                            value = font_family,
                            options = Signal::derive_local(move || font_options.get()),
                            label = Signal::derive_local(|| text("annotation-font")),
                            search_label = Signal::derive_local(|| text("font-search")),
                            empty_text = Signal::derive_local(|| text("font-no-results")),
                            placeholder = Signal::derive_local(|| text("inspector-mixed")),
                        )
                    }
                }
            })}
            {move || {
                show_stroke_width.get().then(|| {
                    view! {
                        SizeRow(
                            page = page,
                            target = target,
                            dimension = Dimension::Stroke,
                            values = values,
                        )
                    }
                    .into_view()
                })
            }}
            {size_rows}
            {fill_row}
            {move || {
                show_stroke_style.get().then(|| {
                    style_choice_row(
                        page,
                        values,
                        "inspector-style-dash",
                        &STROKE_STYLE_OPTIONS,
                        |v| v.stroke_style,
                        crate::features::edit_canvas::ToolFsm::apply_stroke_style,
                    )
                })
            }}
            {text_backdrop_row}
            {spotlight_shape_row}
            {spotlight_dim_row}
            {move || {
                show_corner_radius.get().then(|| {
                    view! {
                        SizeRow(
                            page = page,
                            target = target,
                            dimension = Dimension::CornerRadius,
                            values = values,
                        )
                    }
                    .into_view()
                })
            }}
            {show_marker_number.then(|| {
                view! { NumberStepperRow(page = page, target = target, values = values) }.into_view()
            })}
        }
    })
}
