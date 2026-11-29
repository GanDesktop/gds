//! Search scope and structured filters share the query that drives the offline index.
use super::*;
use gds::ui::field::FieldLabelProps;
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectValueProps,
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
        AnyView::new(view! {
            box(class="mail-search-scope",class:mail-hidden=move || self.unified.get()) {
                Select(value=scope) {
                    SelectTrigger(label=text("mail-search-scope")) { SelectValue() }
                    SelectContent {
                        {choices.map(|(range,key,label)| {
                            let folder=match self.origin.get_untracked() {
                                Some(Origin::Account {folder:Some(folder),..})=>folder,
                                _=>mail.active_folder.get_untracked(),
                            };
                            let title=if range==Range::Folder { gds::t_untracked!("mail-search-folder",folder=folder) } else { text(label) };
                            view!{SelectItem(value=key,text=title.clone()) {{title}}}.into_view()
                        }).into_iter().collect::<Vec<_>>()}
                    }
                }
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
        let title = text(label);
        let accessible = title.clone();
        let value = Binding::controlled(
            Signal::derive_local(move || self.criteria.with(|values| read(values).clone())),
            move |value| self.criteria.update(|values| *write(values) = value),
        );
        AnyView::new(view! {
            column(class="mail-search-field") {
                FieldLabel(on:click=move |_|input.focus()) {{title.clone()}}
                InputField(node_ref=input,compact=true,label=accessible,value=value)
            }
        })
    }

    pub(super) fn filter_panel(self, mail: Mailbox) -> AnyView {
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
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,toggled=Signal::derive_local(move||self.criteria.with(|f|f.unread)),
                        on:click=move |_|self.criteria.update(|f|f.unread = !f.unread)) {{text("mail-search-unread")}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,toggled=Signal::derive_local(move||self.criteria.with(|f|f.attachments)),
                        on:click=move |_|self.criteria.update(|f|f.attachments = !f.attachments)) {{text("mail-search-with-files")}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_| {
                        self.criteria.set(Criteria::default()); self.run(mail,0,false);
                    }) {{text("mail-search-clear")}}
                    Button(size=ButtonSize::Sm,on:click=move |_| self.run(mail,0,false)) {{text("mail-search-apply")}}
                }
            }
        })
    }
}
