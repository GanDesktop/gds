//! Data-driven GDS single-select dropdown modeled after GPUI Kit `Select` over `zgui_ui::Select`.

#[cfg(test)]
mod tests;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view::{AttrName, current_host};
use zgui::vocab::{PointerButton, Role};
use zgui::{component, include_css, view};
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps as ZuiSelectProps, SelectStyle,
    SelectTriggerProps, SelectTriggerSize, SelectValueProps,
};
use zgui_ui_primitives::{Binding, Controllable};

use crate::ui::icon::{IconName, IconProps};
use crate::ui::support::i18n_text_or;

const ZUI_SELECT_SHEET: &str = "zui-select";
const SELECT_SHEET: &str = "gds-ui-select";
const SELECT_CSS: &str = include_css!("select.css");

fn install_select_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_SELECT_SHEET, SelectStyle::CSS);
        zgui::view::install_stylesheet(SELECT_SHEET, SELECT_CSS);
    }
}

/// One option entry rendered inside a [`SelectField`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectOption {
    pub value: String,
    pub label: String,
    pub icon: Option<IconName>,
    pub swatch_css: Option<String>,
    pub disabled: bool,
}

impl SelectOption {
    /// Creates an enabled [`SelectOption`] with a machine `value` and display `label`.
    #[must_use]
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            icon: None,
            swatch_css: None,
            disabled: false,
        }
    }

    #[must_use]
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub fn swatch(mut self, css_color: impl Into<String>) -> Self {
        self.swatch_css = Some(css_color.into());
        self
    }

    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// Unified GDS single-select dropdown wrapping `zgui_ui::Select` with optional swatches, icons, and inline clear control.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn SelectField(
    #[prop(into, optional)] value: Binding<String>,
    #[prop(into, optional)] default_value: Option<String>,
    #[prop(optional)] on_change: Option<UnsyncCallback<String>>,
    #[prop(into, optional)] open: Binding<bool>,
    #[prop(into)] options: Signal<Vec<SelectOption>, LocalStorage>,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(default = false)] compact: bool,
    #[prop(default = false)] clearable: bool,
    #[prop(optional)] on_clear: Option<UnsyncCallback<()>>,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] invalid: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<String>,
    #[prop(optional)] labelled_by: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_select_stylesheet();
    let trigger_size = if compact {
        SelectTriggerSize::Sm
    } else {
        SelectTriggerSize::Md
    };
    let chosen = Controllable::new(value, default_value.unwrap_or_default(), on_change);
    let inner_binding = Binding::controlled(
        Signal::derive_local(move || chosen.get()),
        move |next: String| chosen.set(next),
    );
    let show_clear =
        Signal::derive_local(move || clearable && !disabled.get() && !chosen.get().is_empty());
    let clear_label = Signal::derive_local(|| i18n_text_or("select-clear", "Clear selection"));

    let trigger_attrs = Attrs::new()
        .attribute(AttrName::new("data-invalid"), move || {
            invalid.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-has-clear"), move || {
            show_clear.get().then(|| "true".to_owned())
        });

    let (host_class, trigger_class) = if clearable {
        (class, Classes::default())
    } else {
        (Classes::default(), class)
    };

    let select_view = view! {
        ZuiSelect(value = inner_binding, open = open) {
            SelectTrigger(
                size = trigger_size,
                disabled = disabled,
                invalid = invalid,
                label = label,
                labelled_by = labelled_by,
                class = "gds-select-field",
                class = trigger_class,
                {..trigger_attrs},
                {..attrs}
            ) {
                {if let Some(ph) = placeholder {
                    AnyView::new(view! { SelectValue(placeholder = ph) })
                } else {
                    AnyView::new(view! { SelectValue() })
                }}
            }
            SelectContent(class = "gds-select-content") {
                {move || {
                    options
                        .get()
                        .into_iter()
                        .map(|opt| {
                            let val = opt.value;
                            let text_label = opt.label;
                            let icon = opt.icon;
                            let swatch = opt.swatch_css;
                            let item_disabled = opt.disabled;
                            AnyView::new(view! {
                                SelectItem(
                                    value = val,
                                    text = text_label.clone(),
                                    disabled = Signal::stored_local(item_disabled),
                                ) {
                                    row(class = "gds-select-option") {
                                        {swatch.map(|css| {
                                            AnyView::new(view! {
                                                box(
                                                    class = "gds-select-option__swatch",
                                                    style:background-color = css,
                                                    a11y:hidden = true,
                                                ) {}
                                            })
                                        })}
                                        {icon.map(|name| {
                                            AnyView::new(view! { Icon(name = name, size = 13.0) })
                                        })}
                                        text(class = "gds-select-option__label") {{text_label}}
                                    }
                                }
                            })
                        })
                        .collect::<Vec<_>>()
                }}
            }
        }
    };

    if !clearable {
        return AnyView::new(select_view);
    }

    AnyView::new(view! {
        box(class = "gds-select-host", class = host_class) {
            {select_view}
            {move || {
                show_clear.get().then(|| AnyView::new(view! {
                    control(
                        class = "gds-select-clear",
                        tabindex = Focus::Sequential,
                        a11y:role = Role::Button,
                        a11y:label = clear_label.get(),
                        on:pointer_down = |ev: &mut EventCx<'_, events::PointerDown>| {
                            if ev.button == Some(PointerButton::Primary) {
                                ev.prevent_default();
                                ev.stop_propagation();
                            }
                        },
                        on:click = move |ev: &mut EventCx<'_, events::Click>| {
                            ev.stop_propagation();
                            chosen.set(String::new());
                            if let Some(cb) = on_clear {
                                cb.run(());
                            }
                        },
                    ) {
                        Icon(name = IconName::X, size = 12.0)
                    }
                }))
            }}
        }
    })
}
