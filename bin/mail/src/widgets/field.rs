//! A compact, visibly labeled text input used in mail forms.
use gds::ui::{
    FormFieldProps,
    field::{InputFieldProps, PasswordFieldProps},
};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

#[component]
pub(crate) fn LabeledInput(
    label: String,
    #[prop(into)] value: Binding<String>,
    #[prop(default = false)] secure: bool,
) -> impl IntoView {
    let input = NodeRef::new();
    let caption = NodeRef::new();
    let caption_text = label.clone();
    view! {
        FormField(
            label = caption_text,
            label_ref = caption,
            for_control = input,
            style:max-width = "500px",
        ) {
            {if secure {
                AnyView::new(view! {
                    PasswordField(
                        node_ref = input,
                        labelled_by = caption,
                        label = label,
                        value = value,
                        leading_icon = None,
                        compact = true,
                    )
                })
            } else {
                AnyView::new(view! {
                    InputField(
                        node_ref = input,
                        labelled_by = caption,
                        label = label,
                        value = value,
                        compact = true,
                    )
                })
            }}
        }
    }
}
