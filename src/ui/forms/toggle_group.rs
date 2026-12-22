//! Single- and multi-select [`ToggleGroup`] modeled after GPUI Kit `ToggleGroup` over `zgui_ui::ToggleGroup`.

#[cfg(test)]
mod tests;

pub use zgui_ui::ToggleSelection as ToggleGroupSelection;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view::{AttrName, current_host};
use zgui::{component, include_css, view};
use zgui_ui::{
    ToggleGroupItemProps, ToggleGroupProps as ZuiToggleGroupProps, ToggleGroupStyle, ToggleStyle,
};
use zgui_ui_primitives::{Binding, Controllable};

use crate::ui::icon::{IconName, IconProps};

const ZUI_TOGGLE_SHEET: &str = "zui-toggle";
const ZUI_TOGGLE_GROUP_SHEET: &str = "zui-toggle-group";
const TOGGLE_GROUP_SHEET: &str = "gds-ui-toggle-group";
const TOGGLE_GROUP_CSS: &str = include_css!("toggle_group.css");

fn install_toggle_group_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_TOGGLE_SHEET, ToggleStyle::CSS);
        zgui::view::install_stylesheet(ZUI_TOGGLE_GROUP_SHEET, ToggleGroupStyle::CSS);
        zgui::view::install_stylesheet(TOGGLE_GROUP_SHEET, TOGGLE_GROUP_CSS);
    }
}

/// One toggle chip inside a [`ToggleGroup`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToggleOption {
    pub value: String,
    pub label: String,
    pub icon: Option<IconName>,
    pub disabled: bool,
}

impl ToggleOption {
    #[must_use]
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            icon: None,
            disabled: false,
        }
    }

    #[must_use]
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// Keyboard-navigable row of single- or multi-selectable toggle chips.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn ToggleGroup(
    #[prop(into, optional)] values: Binding<Vec<String>>,
    #[prop(default = ToggleGroupSelection::Single)] selection: ToggleGroupSelection,
    #[prop(optional)] on_change: Option<UnsyncCallback<Vec<String>>>,
    #[prop(into)] options: Signal<Vec<ToggleOption>, LocalStorage>,
    #[prop(default = false)] compact: bool,
    #[prop(default = false)] stretch: bool,
    #[prop(default = false)] disallow_empty: bool,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<String>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_toggle_group_stylesheet();
    let own = Attrs::new()
        .attribute(
            AttrName::new("data-compact"),
            compact.then(|| "true".to_owned()),
        )
        .attribute(
            AttrName::new("data-stretch"),
            stretch.then(|| "true".to_owned()),
        );
    let inner_value = if disallow_empty {
        let held = Controllable::new(values, Vec::new(), on_change);
        Binding::controlled(
            Signal::derive_local(move || held.get()),
            move |next: Vec<String>| {
                if next.is_empty() && !held.get_untracked().is_empty() {
                    return;
                }
                held.set(next);
            },
        )
    } else {
        values
    };
    let forwarded_change = if disallow_empty { None } else { on_change };
    view! {
        ZuiToggleGroup(
            value = inner_value,
            selection = selection,
            spacing = 1.0,
            on_change = forwarded_change,
            disabled = disabled,
            label = label,
            class = "gds-toggle-group",
            {..own},
            class = class,
            {..attrs}
        ) {
            {move || {
                options
                    .get()
                    .into_iter()
                    .map(|opt| {
                        let val = opt.value;
                        let lbl = opt.label;
                        let icon = opt.icon;
                        let item_disabled = opt.disabled;
                        AnyView::new(view! {
                            ToggleGroupItem(
                                value = val,
                                label = lbl.clone(),
                                disabled = Signal::stored_local(item_disabled),
                                class = "gds-toggle-group__item",
                            ) {
                                {icon.map(|name| AnyView::new(view! { Icon(name = name, size = 13.0) }))}
                                text {{lbl}}
                            }
                        })
                    })
                    .collect::<Vec<_>>()
            }}
        }
    }
}
