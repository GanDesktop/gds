use zgui::prelude::*;
use zgui::reactive::{LocalStorage, UnsyncCallback};
use zgui::{component, view};
use zgui_ui::TextareaProps;
use zgui_ui_primitives::Binding;

use super::install_field_stylesheets;

/// Multi-line GDS input editor delegating to `zgui_ui::Textarea`.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn TextareaField(
    #[prop(into, optional)] value: Binding<String>,
    #[prop(into, optional)] default_value: Option<String>,
    #[prop(into, optional)] placeholder: Option<String>,
    #[prop(optional)] on_change: Option<UnsyncCallback<String>>,
    #[prop(into, default = Signal::stored_local(false))] disabled: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] read_only: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] invalid: Signal<bool, LocalStorage>,
    #[prop(into, optional)] label: Option<String>,
    #[prop(optional)] labelled_by: Option<NodeRef>,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_field_stylesheets();
    view! {
        Textarea(
            value = value,
            default_value = default_value,
            placeholder = placeholder,
            on_change = on_change,
            disabled = disabled,
            read_only = read_only,
            invalid = invalid,
            label = label,
            labelled_by = labelled_by,
            node_ref = node_ref,
            class = "gds-textarea-field",
            class = class,
            {..attrs}
        )
    }
}
