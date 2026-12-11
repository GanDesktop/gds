use super::*;
use crate::entities::contacts::email_key;
use crate::widgets::field::LabeledInputProps;
use gds::ui::{
    IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::{FieldLabelProps, InputFieldProps, TextareaFieldProps},
    page::{ContentPageProps, PageContentProps, PageHeaderProps, PageNoticeProps, PageTitleProps},
};
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectValueProps,
    TabsContentProps, TabsListProps, TabsListVariant, TabsProps, TabsTriggerProps,
};
use zgui_ui_primitives::Binding;

impl Tab {
    const ALL: [Self; 5] = [
        Self::People,
        Self::Groups,
        Self::Recent,
        Self::Hidden,
        Self::Remote,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::People => "mail-contacts-people",
            Self::Groups => "mail-contacts-groups",
            Self::Recent => "mail-contacts-recent",
            Self::Hidden => "mail-contacts-hidden",
            Self::Remote => "mail-dav-sources",
        }
    }
}

pub(super) fn binding(s: RwSignal<String>) -> Binding<String> {
    Binding::controlled(Signal::derive_local(move || s.get()), move |v| s.set(v))
}
impl Contacts {
    pub(in crate::pages::mailbox) fn page(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            ContentPage {
                PageHeader { PageTitle {{text("mail-contacts")}} }
                {move || self.notice.with(|s| !s.is_empty()).then(|| view! {
                    PageNotice(a11y:role=Role::Alert) { text {{move || self.notice.get()}} }
                }.into_view())}
                PageContent(class="mail-contacts-content") {
                    {move || match self.editing.get() {
                        Some(edit) => AnyView::new(view! {scroll(class="mail-contacts-editor"){ {self.form(mail, edit)} }}),
                        None => self.overview(mail),
                    }}
                }
            }
        })
    }
    fn overview(self, mail: Mailbox) -> AnyView {
        let selected = Binding::controlled(
            Signal::derive_local(move || self.tab.get().key().to_owned()),
            move |next: String| {
                if let Some(tab) = Tab::ALL.into_iter().find(|tab| tab.key() == next) {
                    self.switch(tab);
                }
            },
        );
        let compact = AnyView::new(view! {
            column(class="mail-contacts-compact"){
                Select(value=selected){
                    SelectTrigger(class="mail-contacts-select",label=text("mail-contacts")){SelectValue()}
                    SelectContent {
                        {Tab::ALL.into_iter().map(|tab|{
                            let key=tab.key();
                            let title=text(key);
                            AnyView::new(view!{SelectItem(value=key,text=title.clone()){{title}}})
                        }).collect::<Vec<_>>()}
                    }
                }
            }
        });
        let triggers = Tab::ALL
            .into_iter()
            .map(|tab| {
                let key = tab.key();
                AnyView::new(view! {
                    TabsTrigger(value=key,a11y:label=text(key)){{text(key)}}
                })
            })
            .collect::<Vec<_>>();
        let panels = Tab::ALL.into_iter().map(|tab| {
            let key = tab.key();
            AnyView::new(view! {TabsContent(value=key,class="mail-contacts-panel"){
                {move || if tab == Tab::Remote { self.remote.view(self,mail) } else { self.local_catalogue(mail,tab) }}
            }})
        }).collect::<Vec<_>>();
        AnyView::new(view! {
            Tabs(value=selected,class="mail-contacts-tabs"){
                column(class="mail-contacts-wide-nav"){
                    TabsList(variant=TabsListVariant::Line,class="mail-contacts-tab-list"){{triggers}}
                }
                {compact}
                {panels}
            }
        })
    }

    fn local_catalogue(self, mail: Mailbox, tab: Tab) -> AnyView {
        AnyView::new(view! {column(class="mail-contacts-catalogue"){
            row(class="mail-contacts-controls"){
                InputField(label=text("mail-contacts-search"),placeholder=text("mail-contacts-search"),compact=true,value=binding(self.filter)) {}
                {match tab {
                    Tab::People=>Some(AnyView::new(view!{Button(size=ButtonSize::Sm,icon=IconName::Plus,on:click=move |_| self.edit(Edit::Person(None),String::new(),String::new(),vec![])) {{text("mail-contacts-new-person")}}})),
                    Tab::Groups=>Some(AnyView::new(view!{Button(size=ButtonSize::Sm,icon=IconName::Plus,on:click=move |_| self.edit(Edit::Group(None),String::new(),String::new(),vec![])) {{text("mail-contacts-new-group")}}})),
                    _=>None
                }}
            }
            scroll(class="mail-contacts-list"){column{ {move||self.rows(mail)} }}
        }})
    }
    fn rows(self, mail: Mailbox) -> Vec<AnyView> {
        let dir = self.directory.get();
        let term = self.filter.get().trim().to_lowercase();
        let limit = self.limit.get();
        let mut rows = vec![];
        let mut row = |label: String, action: Box<dyn Fn()>| {
            if label.to_lowercase().contains(&term) && rows.len() <= limit {
                rows.push(AnyView::new(view!{Button(size=ButtonSize::Sm,class="mail-contacts-row",variant=ButtonVariant::Ghost,on:click=move |_|action()) {{label}}}));
            }
        };
        match self.tab.get() {
            Tab::Remote => {}
            Tab::People => {
                for p in &dir.catalogue.people {
                    let emails = p
                        .addresses
                        .iter()
                        .map(|a| a.email.as_str())
                        .collect::<Vec<_>>();
                    let label = format!("{} · {}", p.name, emails.join(", "));
                    let emails = emails.join("\n");
                    let p = p.clone();
                    row(
                        label,
                        Box::new(move || {
                            self.edit(
                                Edit::Person(Some((p.id.clone(), p.revision))),
                                p.name.clone(),
                                emails.clone(),
                                vec![],
                            )
                        }),
                    );
                }
            }
            Tab::Groups => {
                for g in &dir.catalogue.groups {
                    let item = g.clone();
                    row(
                        format!("{} ({})", g.name, g.members.len()),
                        Box::new(move || {
                            self.edit(
                                Edit::Group(Some((item.id.clone(), item.revision))),
                                item.name.clone(),
                                String::new(),
                                item.members.clone(),
                            )
                        }),
                    );
                }
            }
            Tab::Recent => {
                for email in &dir.recent {
                    let key = email_key(email);
                    if !dir.hidden.contains(&key) {
                        row(
                            format!("{} · {}", email, text("mail-contacts-hide")),
                            Box::new(move || self.hide(mail, key.clone())),
                        );
                    }
                }
            }
            Tab::Hidden => {
                let mut keys = dir.hidden.iter().collect::<Vec<_>>();
                keys.sort();
                for key in keys {
                    let key = key.clone();
                    let label = key
                        .strip_prefix("email:")
                        .map(str::to_owned)
                        .or_else(|| {
                            dir.catalogue
                                .groups
                                .iter()
                                .find(|g| crate::entities::contacts::group_key(&g.id) == key)
                                .map(|g| g.name.clone())
                        })
                        .unwrap_or_else(|| key.clone());
                    row(
                        format!("{} · {}", label, text("mail-contacts-unhide")),
                        Box::new(move || {
                            let owner = contacts::scope(&mail.account.get_value());
                            let k = key.clone();
                            self.change(mail, move |db| db.unhide(&owner, &k));
                        }),
                    );
                }
            }
        }
        if rows.len() > limit {
            rows.pop();
            rows.push(self.more());
        }
        if rows.is_empty() {
            rows.push(AnyView::new(
                view! {text(class="mail-compose-hint") {{text("mail-contacts-empty")}}},
            ));
        }
        rows
    }
    pub(super) fn more(self) -> AnyView {
        AnyView::new(
            view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.limit.update(|n|*n+=50)) {{text("mail-contacts-more")}}},
        )
    }
    fn form(self, mail: Mailbox, edit: Edit) -> AnyView {
        let person = matches!(edit, Edit::Person(_));
        let existing = matches!(edit, Edit::Person(Some(_)) | Edit::Group(Some(_)));
        let busy = Signal::derive_local(move || self.busy.get());
        let emails = NodeRef::new();
        let emails_label = NodeRef::new();
        let details = if person {
            AnyView::new(view! {column {
                FieldLabel(node_ref=emails_label,on:click=move |_|emails.focus()) {{text("mail-contacts-emails")}}
                TextareaField(node_ref=emails,labelled_by=emails_label,label=text("mail-contacts-emails"),class="mail-contacts-emails",value=binding(self.emails))
            }})
        } else {
            self.member_picker()
        };
        AnyView::new(view! {column(class="mail-contacts-inner"){
            LabeledInput(label=text("mail-contacts-name"),value=binding(self.name)) {}
            {details}
            row(class="mail-contacts-controls"){
                Button(size=ButtonSize::Sm,disabled=busy,on:click=move |_|self.save(mail,false)) {{text("mail-contacts-save")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=busy,on:click=move |_|self.switch(self.tab.get_untracked())) {{text("mail-file-cancel")}}
                {existing.then(||AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=busy,on:click=move |_|self.removing.set(true)) {{text("mail-contacts-delete")}}}))}
            }
            {move||self.removing.get().then(||view!{row(class="mail-contacts-controls"){
                text {{move||self.name.get()}}
                Button(size=ButtonSize::Sm,disabled=busy,on:click=move |_|self.save(mail,true)) {{text("mail-contacts-confirm-delete")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.removing.set(false)) {{text("mail-file-cancel")}}
            }})}
        }})
    }
    fn member_picker(self) -> AnyView {
        AnyView::new(view! {column(class="mail-contacts-inner"){
            InputField(label=text("mail-contacts-members"),placeholder=text("mail-contacts-members"),value=binding(self.filter),compact=true)
            scroll(class="mail-contacts-scroll"){column{
                {move||{
                    let query=self.filter.get().to_lowercase();let directory=self.directory.get();let limit=self.limit.get();
                    let mut rows=vec![];
                    for p in &directory.catalogue.people{for a in &p.addresses{
                        let label=format!("{} <{}>",p.name,a.email);
                        if !label.to_lowercase().contains(&query){continue}
                        if rows.len()==limit{rows.push(self.more());return rows;}
                        let id=a.id.clone();let marker=id.clone();
                        rows.push(AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,class="mail-contacts-row",on:click=move |_|self.members.update(|items|{
                            if let Some(i)=items.iter().position(|v|v==&id){items.remove(i);}else{items.push(id.clone());}
                        })) {{move||if self.members.with(|m|m.contains(&marker)){format!("✓ {label}")}else{label.clone()}}}}));
                    }}rows
                }}
            }}
        }})
    }
}
