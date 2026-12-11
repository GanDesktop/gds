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
        AnyView::new(view! {
            column(class="mail-account-section-box") {
                text(class="mail-account-field-label") {{text("mail-account-sent-policy")}}
                Select(value=selected) {
                    SelectTrigger(class="mail-account-select",label=text("mail-account-sent-policy")) { SelectValue() }
                    SelectContent {{choices.into_iter().map(|(value,key)|{let caption=text(key);
                        view!{SelectItem(value=value,text=caption.clone()){{caption}}}.into_view()
                    }).collect::<Vec<_>>()}}
                }
                {field("mail-account-sent-folder",self.folder,false)}
                text(class="mail-account-secondary") {{text("mail-account-sent-help")}}
            }
        })
    }
}
