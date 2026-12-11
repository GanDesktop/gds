//! A compact, visibly labeled text input used in mail forms.
use gds::ui::field::{FieldLabelProps, InputFieldProps};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

#[component]
pub(crate) fn LabeledInput(
    label: String,
    #[prop(into)] value: Binding<String>,
    #[prop(default = false)] secure: bool,
) -> impl IntoView {
    zgui::view::install_stylesheet(
        "gds-mail-labeled-input",
        ".mail-labeled-input { width: 100%; max-width: 500px; min-width: 0; gap: 4px; }",
    );
    let input = NodeRef::new();
    let caption = NodeRef::new();
    let caption_text = label.clone();
    view! {
        column(class="mail-labeled-input") {
            FieldLabel(node_ref=caption, on:click=move |_| input.focus()) {{caption_text}}
            InputField(node_ref=input, labelled_by=caption, label=label, value=value,
                compact=true, secure=Signal::stored_local(secure))
        }
    }
}
