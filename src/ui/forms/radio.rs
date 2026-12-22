//! Data-driven GDS [`RadioGroup`] modeled after GPUI Kit `RadioGroup` over `zgui_ui::RadioGroup`.

#[cfg(test)]
mod tests;

pub use zgui_ui_primitives::Orientation as RadioOrientation;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view::current_host;
use zgui::{component, include_css, view};
use zgui_ui::{
    RadioGroupItemProps, RadioGroupProps as ZuiRadioGroupProps, RadioGroupStyle, RadioItemStyle,
};
use zgui_ui_primitives::{Binding, Controllable};

const ZUI_RADIO_GROUP_SHEET: &str = "zui-radio-group";
const ZUI_RADIO_ITEM_SHEET: &str = "zui-radio-group-item";
const RADIO_SHEET: &str = "gds-ui-radio";
const RADIO_CSS: &str = include_css!("radio.css");

fn install_radio_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_RADIO_GROUP_SHEET, RadioGroupStyle::CSS);
        zgui::view::install_stylesheet(ZUI_RADIO_ITEM_SHEET, RadioItemStyle::CSS);
        zgui::view::install_stylesheet(RADIO_SHEET, RADIO_CSS);
    }
}

/// One selectable radio choice in a [`RadioGroup`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RadioOption {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
    pub disabled: bool,
}

impl RadioOption {
    #[must_use]
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            description: None,
            disabled: false,
        }
    }

    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// Accessible single-choice radio group styled with GDS tokens.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn RadioGroup(
    #[prop(into, optional)] value: Binding<String>,
    #[prop(into, optional)] default_value: Option<String>,
    #[prop(optional)] on_change: Option<UnsyncCallback<String>>,
    #[prop(into)] options: Signal<Vec<RadioOption>, LocalStorage>,
    #[prop(default = RadioOrientation::Vertical)] orientation: RadioOrientation,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<String>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_radio_stylesheet();
    let held = Controllable::new(value, default_value.unwrap_or_default(), on_change);
    let inner_binding = Binding::controlled(
        Signal::derive_local(move || held.get()),
        move |next: String| held.set(next),
    );

    view! {
        ZuiRadioGroup(
            value = inner_binding,
            disabled = disabled,
            orientation = orientation,
            label = label,
            class = "gds-radio-group",
            class = class,
            {..attrs}
        ) {
            {move || {
                options
                    .get()
                    .into_iter()
                    .map(|opt| {
                        let lbl_ref = NodeRef::new();
                        let item_ref = NodeRef::new();
                        let item_disabled = opt.disabled;
                        let val = opt.value;
                        let click_val = val.clone();
                        let title = opt.label;
                        let desc = opt.description;
                        AnyView::new(view! {
                            row(
                                class = "gds-radio-option",
                                attr:data-disabled = move || {
                                    (item_disabled || disabled.get()).then(|| "true".to_owned())
                                },
                            ) {
                                RadioGroupItem(
                                    value = val,
                                    disabled = Signal::stored_local(item_disabled),
                                    labelled_by = Some(lbl_ref),
                                    node_ref = Some(item_ref),
                                    class = "gds-radio-item",
                                )
                                column(
                                    class = "gds-radio-text",
                                    on:click = move |_| {
                                        if !item_disabled && !disabled.get_untracked() {
                                            item_ref.focus();
                                            held.set(click_val.clone());
                                        }
                                    },
                                ) {
                                    text(node_ref = lbl_ref, class = "gds-radio-label") {{title}}
                                    {desc.map(|d| {
                                        AnyView::new(view! {
                                            text(class = "gds-radio-desc") {{d}}
                                        })
                                    })}
                                }
                            }
                        })
                    })
                    .collect::<Vec<_>>()
            }}
        }
    }
}
