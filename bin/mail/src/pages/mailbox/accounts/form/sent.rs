use super::*;

#[derive(Clone, Copy)]
pub(super) struct Fields {
    mode: RwSignal<String>,
    folder: RwSignal<String>,
}

impl Fields {
    pub(super) fn new(prior: Option<&Settings>) -> Self {
        Self {
            mode: RwSignal::new(prior.and_then(|v| v.sent_mode.clone()).unwrap_or_default()),
            folder: RwSignal::new(
                prior
                    .and_then(|v| v.sent_folder.clone())
                    .unwrap_or_default(),
            ),
        }
    }
    pub(super) fn settings(self) -> (Option<String>, Option<String>) {
        let mode = self.mode.get_untracked();
        let folder = self.folder.get_untracked();
        (
            (!mode.is_empty()).then_some(mode),
            (!folder.is_empty()).then_some(folder),
        )
    }
    pub(super) fn view(self) -> AnyView {
        let choices = [
            ("unset", "mail-account-sent-unset"),
            ("server", "mail-account-sent-server"),
            ("append", "mail-account-sent-append"),
        ];
        let selected = Binding::controlled(
            Signal::derive_local(move || {
                let mode = self.mode.get();
                if mode.is_empty() {
                    "unset".to_owned()
                } else {
                    mode
                }
            }),
            move |v: String| self.mode.set(if v == "unset" { String::new() } else { v }),
        );
        let policy_label = NodeRef::new();
        let policy_options: Vec<SelectOption> = choices
            .into_iter()
            .map(|(value, key)| SelectOption::new(value, text(key)))
            .collect();
        AnyView::new(view! {
            column(class="mail-account-section-box") {
                FormField(
                    label = text("mail-account-sent-policy"),
                    label_ref = policy_label,
                    class = "mail-account-field",
                ) {
                    SelectField(
                        value = selected,
                        options = policy_options,
                        labelled_by = policy_label,
                        label = text("mail-account-sent-policy"),
                        class = "mail-account-select",
                    )
                }
                {field("mail-account-sent-folder",self.folder,false)}
                text(class="mail-account-secondary") {{text("mail-account-sent-help")}}
            }
        })
    }
}
