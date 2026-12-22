//! Three-state accessible [`Checkbox`] modeled after GPUI Kit `Checkbox` over `zgui_ui::Checkbox`.

#[cfg(test)]
mod tests;

pub use zgui_ui::Checked as CheckboxState;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view::{AttrName, current_host};
use zgui::{component, include_css, view};
use zgui_ui::{CheckboxProps as ZuiCheckboxProps, CheckboxStyle};
use zgui_ui_primitives::{Binding, Controllable};

const ZUI_CHECKBOX_SHEET: &str = "zui-checkbox";
const CHECKBOX_SHEET: &str = "gds-ui-checkbox";
const CHECKBOX_CSS: &str = include_css!("checkbox.css");

fn install_checkbox_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_CHECKBOX_SHEET, CheckboxStyle::CSS);
        zgui::view::install_stylesheet(CHECKBOX_SHEET, CHECKBOX_CSS);
    }
}

/// Visual size tier for [`Checkbox`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckboxSize {
    Sm,
    #[default]
    Md,
}

impl CheckboxSize {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sm => "sm",
            Self::Md => "md",
        }
    }
}

/// Adapts a binary `bool` state signal + writer into a controlled [`Binding<CheckboxState>`].
pub fn bool_binding(
    checked: Signal<bool, LocalStorage>,
    on_toggle: impl Fn(bool) + 'static,
) -> Binding<CheckboxState> {
    Binding::controlled(
        Signal::derive_local(move || {
            if checked.get() {
                CheckboxState::Yes
            } else {
                CheckboxState::No
            }
        }),
        move |next: CheckboxState| on_toggle(next == CheckboxState::Yes),
    )
}

/// Accessible three-state GDS checkbox with optional visible label and description.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn Checkbox(
    #[prop(into, optional)] checked: Binding<CheckboxState>,
    #[prop(into, default = CheckboxState::No)] default_checked: CheckboxState,
    #[prop(optional)] on_change: Option<UnsyncCallback<CheckboxState>>,
    #[prop(default = CheckboxSize::Md)] size: CheckboxSize,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] invalid: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] description: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] a11y_label: Option<Signal<String, LocalStorage>>,
    #[prop(optional)] labelled_by: Option<NodeRef>,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_checkbox_stylesheet();
    let label_ref = NodeRef::new();
    let box_ref = node_ref.unwrap_or_default();

    let mut box_attrs = Attrs::new()
        .attribute(AttrName::new("data-size"), Some(size.as_str().to_owned()))
        .attribute(AttrName::new("data-invalid"), move || {
            invalid.get().then(|| "true".to_owned())
        });
    if let Some(a11y) = a11y_label {
        box_attrs = box_attrs.a11y_from(A11yBinding::unspecified().label(move || a11y.get()));
    }

    let resolved_labelled_by = if label.is_some() {
        Some(label_ref)
    } else {
        labelled_by
    };

    if let Some(label_sig) = label {
        let held = Controllable::new(checked, default_checked, on_change);
        let inner_checked = Binding::controlled(
            Signal::derive_local(move || held.get()),
            move |next: CheckboxState| held.set(next),
        );
        return AnyView::new(view! {
            row(
                class = "gds-checkbox-row",
                attr:data-disabled = move || disabled.get().then(|| "true".to_owned()),
                class = class,
                {..attrs},
            ) {
                ZuiCheckbox(
                    checked = inner_checked,
                    disabled = disabled,
                    invalid = invalid,
                    labelled_by = resolved_labelled_by,
                    node_ref = Some(box_ref),
                    class = "gds-checkbox",
                    {..box_attrs}
                )
                column(
                    class = "gds-checkbox-text",
                    on:click = move |_| {
                        if !disabled.get_untracked() {
                            box_ref.focus();
                            let next = match held.get_untracked() {
                                CheckboxState::Yes => CheckboxState::No,
                                CheckboxState::No | CheckboxState::Mixed => CheckboxState::Yes,
                            };
                            held.set(next);
                        }
                    },
                ) {
                    text(node_ref = label_ref, class = "gds-checkbox-label") {{move || label_sig.get()}}
                    {description.map(|desc| {
                        AnyView::new(view! {
                            text(class = "gds-checkbox-desc") {{move || desc.get()}}
                        })
                    })}
                }
            }
        });
    }

    AnyView::new(view! {
        ZuiCheckbox(
            checked = checked,
            default_checked = default_checked,
            on_change = on_change,
            disabled = disabled,
            invalid = invalid,
            labelled_by = resolved_labelled_by,
            node_ref = Some(box_ref),
            class = "gds-checkbox",
            class = class,
            {..box_attrs},
            {..attrs}
        )
    })
}

/// Layout direction for [`CheckboxGroup`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckboxGroupOrientation {
    #[default]
    Vertical,
    Horizontal,
}

impl CheckboxGroupOrientation {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Vertical => "vertical",
            Self::Horizontal => "horizontal",
        }
    }
}

/// One option entry rendered inside a [`CheckboxGroup`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckboxGroupOption {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
    pub disabled: bool,
}

impl CheckboxGroupOption {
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

/// Multi-value checkbox group coordinating a `Vec<String>` selection across [`CheckboxGroupOption`]s.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn CheckboxGroup(
    #[prop(into, optional)] values: Binding<Vec<String>>,
    #[prop(default = Vec::new())] default_values: Vec<String>,
    #[prop(optional)] on_change: Option<UnsyncCallback<Vec<String>>>,
    #[prop(into)] options: Signal<Vec<CheckboxGroupOption>, LocalStorage>,
    #[prop(default = CheckboxGroupOrientation::Vertical)] orientation: CheckboxGroupOrientation,
    #[prop(default = CheckboxSize::Md)] size: CheckboxSize,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_checkbox_stylesheet();
    let held = zgui_ui_primitives::Controllable::new(values, default_values, on_change);
    let mut a11y = A11yBinding::new(zgui::vocab::Role::Group);
    if let Some(lbl) = label {
        a11y = a11y.label(move || lbl.get());
    }
    let own = Attrs::new()
        .attribute(
            AttrName::new("data-orientation"),
            Some(orientation.as_str().to_owned()),
        )
        .a11y_from(a11y);

    view! {
        column(class = "gds-checkbox-group", {..own}, class = class, {..attrs}) {
            {move || {
                let is_group_disabled = disabled.get();
                options
                    .get()
                    .into_iter()
                    .map(|opt| {
                        let val_read = opt.value.clone();
                        let val_write = opt.value;
                        let item_disabled = is_group_disabled || opt.disabled;
                        let item_checked = Signal::derive_local(move || {
                            held.get().iter().any(|v| v == &val_read)
                        });
                        let binding = bool_binding(item_checked, move |next_on: bool| {
                            let mut next = held.get_untracked();
                            if next_on {
                                if !next.iter().any(|v| v == &val_write) {
                                    next.push(val_write.clone());
                                }
                            } else {
                                next.retain(|v| v != &val_write);
                            }
                            held.set(next);
                        });
                        AnyView::new(match opt.description {
                            Some(desc) => view! {
                                Checkbox(
                                    checked = binding,
                                    size = size,
                                    disabled = Signal::stored_local(item_disabled),
                                    label = Signal::stored_local(opt.label),
                                    description = Signal::stored_local(desc),
                                )
                            }
                            .into_view(),
                            None => view! {
                                Checkbox(
                                    checked = binding,
                                    size = size,
                                    disabled = Signal::stored_local(item_disabled),
                                    label = Signal::stored_local(opt.label),
                                )
                            }
                            .into_view(),
                        })
                    })
                    .collect::<Vec<_>>()
            }}
        }
    }
}
