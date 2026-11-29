use super::*;
use crate::entities::contacts::email_key;
use gds::ui::{
    IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
    field::{InputFieldProps, TextareaFieldProps},
};
use zgui_ui_primitives::Binding;

fn binding(s: RwSignal<String>) -> Binding<String> {
    Binding::controlled(Signal::derive_local(move || s.get()), move |v| s.set(v))
}
impl Contacts {
    pub(in crate::pages::mailbox) fn view(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {ModalDialog(open=self.open,size=DialogSize::Lg){
            column(class="mail-contacts-manager"){
                DialogTitle {{text("mail-contacts")}}
                {move||self.notice.with(|s|!s.is_empty()).then(||view!{text(a11y:role=Role::Alert) {{move||self.notice.get()}}})}
                {move||match self.editing.get(){Some(e)=>self.form(mail,e),None=>self.overview(mail)}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.open.set(false)) {{text("mail-close")}}
            }
        }})
    }
    fn overview(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {column(class="mail-contacts-inner"){
            row(class="mail-contacts-controls"){
                {[(Tab::People,"mail-contacts-people"),(Tab::Groups,"mail-contacts-groups"),(Tab::Recent,"mail-contacts-recent"),(Tab::Hidden,"mail-contacts-hidden")].into_iter().map(|(tab,key)|
                    AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.tab.get()==tab),on:click=move |_|self.switch(tab)) {{text(key)}}})).collect::<Vec<_>>()}
            }
            row(class="mail-contacts-controls"){
                InputField(label=text("mail-contacts-search"),placeholder=text("mail-contacts-search"),compact=true,value=binding(self.filter)) {}
                {move||match self.tab.get(){
                    Tab::People=>Some(AnyView::new(view!{Button(size=ButtonSize::Sm,icon=IconName::Plus,on:click=move |_| self.edit(Edit::Person(None),String::new(),String::new(),vec![])) {{text("mail-contacts-new-person")}}})),
                    Tab::Groups=>Some(AnyView::new(view!{Button(size=ButtonSize::Sm,icon=IconName::Plus,on:click=move |_| self.edit(Edit::Group(None),String::new(),String::new(),vec![])) {{text("mail-contacts-new-group")}}})),
                    _=>None
                }}
            }
            scroll(class="mail-contacts-scroll"){column{ {move||self.rows(mail)} }}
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
    fn more(self) -> AnyView {
        AnyView::new(
            view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.limit.update(|n|*n+=50)) {{text("mail-contacts-more")}}},
        )
    }
    fn form(self, mail: Mailbox, edit: Edit) -> AnyView {
        let person = matches!(edit, Edit::Person(_));
        let existing = matches!(edit, Edit::Person(Some(_)) | Edit::Group(Some(_)));
        let busy = Signal::derive_local(move || self.busy.get());
        AnyView::new(view! {column(class="mail-contacts-inner"){
            text {{text("mail-contacts-name")}}
            InputField(label=text("mail-contacts-name"),value=binding(self.name),compact=true) {}
            {if person{AnyView::new(view!{column{
                text {{text("mail-contacts-emails")}}
                TextareaField(label=text("mail-contacts-emails"),class="mail-contacts-emails",value=binding(self.emails))
            }})}else{self.member_picker()}}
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
