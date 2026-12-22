//! Search scope and structured filters share the query that drives the offline index.
use super::*;
use gds::ui::{
    FormFieldProps, SelectFieldProps, SelectOption, ToggleGroupProps, ToggleGroupSelection,
    ToggleOption,
};

impl Search {
    pub(super) fn scope_controls(self, mail: Mailbox) -> AnyView {
        let choices = [
            (Range::Account, "account", "mail-search-all-folders"),
            (Range::Folder, "folder", "mail-search-current-folder"),
            (Range::All, "all", "mail-search-all-accounts"),
        ];
        let scope = Binding::controlled(
            Signal::derive_local(move || {
                match self.range.get() {
                    Range::Account => "account",
                    Range::Folder => "folder",
                    Range::All => "all",
                }
                .to_owned()
            }),
            move |value| {
                if let Some((range, _, _)) = choices.iter().find(|(_, key, _)| *key == value) {
                    self.origin.set(None);
                    self.range.set(*range);
                    self.run(mail, 0, false);
                }
            },
        );
        let options: Vec<SelectOption> = choices
            .into_iter()
            .map(|(_, key, label)| SelectOption::new(key, text(label)))
            .collect();
        AnyView::new(view! {
            box(class="mail-search-scope",class:mail-hidden=move || self.unified.get()) {
                SelectField(
                    value = scope,
                    options = options,
                    label = text("mail-search-scope"),
                )
            }
        })
    }

    fn field(
        self,
        label: &'static str,
        read: fn(&Criteria) -> &String,
        write: fn(&mut Criteria) -> &mut String,
    ) -> AnyView {
        let input = NodeRef::new();
        let label_ref = NodeRef::new();
        let title = text(label);
        let accessible = title.clone();
        let value = Binding::controlled(
            Signal::derive_local(move || self.criteria.with(|values| read(values).clone())),
            move |value| self.criteria.update(|values| *write(values) = value),
        );
        AnyView::new(view! {
            FormField(
                label = title,
                label_ref = label_ref,
                for_control = input,
                class = "mail-search-field",
            ) {
                InputField(
                    node_ref = input,
                    labelled_by = label_ref,
                    compact = true,
                    label = accessible,
                    value = value,
                )
            }
        })
    }

    pub(super) fn filter_panel(self, mail: Mailbox) -> AnyView {
        let filter_flags = Binding::controlled(
            Signal::derive_local(move || {
                self.criteria.with(|f| {
                    let mut active = Vec::new();
                    if f.unread {
                        active.push("unread".to_owned());
                    }
                    if f.attachments {
                        active.push("attachments".to_owned());
                    }
                    active
                })
            }),
            move |next: Vec<String>| {
                self.criteria.update(|f| {
                    f.unread = next.iter().any(|v| v == "unread");
                    f.attachments = next.iter().any(|v| v == "attachments");
                });
            },
        );
        let flag_options = vec![
            ToggleOption::new("unread", text("mail-search-unread")),
            ToggleOption::new("attachments", text("mail-search-with-files")),
        ];
        AnyView::new(view! {
            column(class="mail-search-filters",on:key_down=move |ev: &mut EventCx<'_, events::KeyDown>| {
                if ev.modifiers.is_empty() && ev.key==Key::Named(NamedKey::Enter) { ev.prevent_default();self.run(mail,0,false); }
            }) {
                row(class="mail-search-filter-line") {
                    {self.field("mail-from",|f|&f.sender,|f|&mut f.sender)}
                    {self.field("mail-to",|f|&f.recipient,|f|&mut f.recipient)}
                    {self.field("mail-subject",|f|&f.subject,|f|&mut f.subject)}
                }
                row(class="mail-search-filter-line") {
                    {self.field("mail-search-since",|f|&f.since,|f|&mut f.since)}
                    {self.field("mail-search-before",|f|&f.before,|f|&mut f.before)}
                }
                text(class="mail-search-status") {{text("mail-search-date-format")}}
                row(class="mail-search-filter-line") {
                    ToggleGroup(
                        values = filter_flags,
                        selection = ToggleGroupSelection::Multiple,
                        options = flag_options,
                        compact = true,
                    )
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_| {
                        self.criteria.set(Criteria::default()); self.run(mail,0,false);
                    }) {{text("mail-search-clear")}}
                    Button(size=ButtonSize::Sm,on:click=move |_| self.run(mail,0,false)) {{text("mail-search-apply")}}
                }
            }
        })
    }
}
