use super::{Draft, Mailbox, text};
use crate::features::contacts::{self, Candidate, Mailbox as Address};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::{FieldLabelProps, InputFieldProps},
};
use std::ops::Range;
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

#[derive(Clone)]
struct Query {
    field: &'static str,
    value: String,
    span: Range<usize>,
}
#[derive(Clone, Copy)]
pub(super) struct Completion {
    query: RwSignal<Option<Query>, LocalStorage>,
    cursor: RwSignal<usize>,
    group: RwSignal<Option<(String, Vec<Address>)>, LocalStorage>,
    exclude: RwSignal<Vec<String>>,
}
impl Completion {
    pub(super) fn new() -> Self {
        Self {
            query: RwSignal::new_local(None),
            cursor: RwSignal::new(0),
            group: RwSignal::new_local(None),
            exclude: RwSignal::new(vec![]),
        }
    }
    pub(super) fn close(self) {
        self.query.set(None);
        self.group.set(None);
    }
    fn track(self, key: &'static str, value: String, input: NodeRef) {
        let span = contacts::token(&value, input.selection().map_or(value.len(), |r| r.end));
        if value[span.clone()].trim().is_empty() {
            self.close();
            return;
        }
        self.cursor.set(0);
        self.group.set(None);
        self.query.set(Some(Query {
            field: key,
            value,
            span,
        }));
    }
    fn items(query: Option<&Query>, dir: &contacts::Directory, key: &str) -> Vec<Candidate> {
        query
            .filter(|q| q.field == key)
            .map(|q| dir.suggest(&q.value[q.span.clone()], 6))
            .unwrap_or_default()
    }
    fn insert(
        self,
        draft: Draft,
        field: RwSignal<String, LocalStorage>,
        input: NodeRef,
        addresses: &[Address],
    ) {
        let Some(q) = self.query.get_untracked() else {
            return;
        };
        self.close();
        if q.value == field.get_untracked() && !addresses.is_empty() {
            let (value, caret) = contacts::insert(&q.value, &q.span, addresses);
            draft.binding(field).write(value.clone());
            input.set_value(&value);
            input.focus();
            input.set_selection(caret..caret);
        }
    }
    fn select(
        self,
        draft: Draft,
        field: RwSignal<String, LocalStorage>,
        input: NodeRef,
        item: Candidate,
    ) {
        match item {
            Candidate::Recent { mailbox }
            | Candidate::Contact { mailbox }
            | Candidate::Directory { mailbox, .. } => self.insert(draft, field, input, &[mailbox]),
            Candidate::Group { name, members, .. } => {
                self.exclude.set(vec![]);
                self.group.set(Some((name, members)));
            }
        }
    }
    fn choices(
        self,
        mail: Mailbox,
        key: &'static str,
        field: RwSignal<String, LocalStorage>,
        input: NodeRef,
    ) -> AnyView {
        let draft = mail.draft;
        AnyView::new(move || {
            if !self
                .query
                .with(|q| q.as_ref().is_some_and(|q| q.field == key))
            {
                return AnyView::new(());
            }
            if let Some((group, members)) = self.group.get() {
                return self.group_view(draft, field, input, group, members);
            }
            let choices = Self::items(
                self.query.get().as_ref(),
                &mail.contacts.directory.get(),
                key,
            );
            if choices.is_empty() {
                return AnyView::new(());
            }
            AnyView::new(
                view! {column(class="mail-recipient-choices",a11y:label=text("mail-contacts-suggestions")){
                    {choices.into_iter().enumerate().map(|(i,item)|{
                        let label=match &item{Candidate::Group{name,members,..}=>format!("{} · {} ({})",name,text("mail-contacts-group"),members.len()),
                            Candidate::Directory{mailbox,source}=>format!("{} · {}",mailbox.display(),source),Candidate::Contact{mailbox}=>mailbox.display(),Candidate::Recent{mailbox}=>format!("{} · {}",mailbox.email,text("mail-contacts-recent"))};
                        let suggestion=item.key();
                        AnyView::new(view!{row(class="mail-recipient-row"){
                            Button(class="mail-recipient-choice",class:mail-recipient-current=move||self.cursor.get()==i,size=ButtonSize::Sm,variant=ButtonVariant::Ghost,
                                on:click=move |_|self.select(draft,field,input,item.clone())) {{label}}
                            Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|{mail.contacts.hide(mail,suggestion.clone());self.close();}) {{text("mail-contacts-hide")}}
                        }})
                    }).collect::<Vec<_>>()}
                }},
            )
        })
    }
    fn group_view(
        self,
        draft: Draft,
        field: RwSignal<String, LocalStorage>,
        input: NodeRef,
        name: String,
        members: Vec<Address>,
    ) -> AnyView {
        let choices = members.clone();
        AnyView::new(view! {column(class="mail-recipient-choices"){
            text {{name}}
            scroll(class="mail-group-preview"){column{
                {choices.into_iter().map(|a|{
                    let key=a.email;let marker=key.clone();let label=if a.name.is_empty(){key.clone()}else{format!("{} <{}>",a.name,key)};
                    AnyView::new(view!{Button(size=ButtonSize::Sm,class="mail-contacts-row",variant=ButtonVariant::Ghost,on:click=move |_|self.exclude.update(|v|{
                        if let Some(i)=v.iter().position(|s|s==&key){v.remove(i);}else{v.push(key.clone());}
                    })) {{move||if self.exclude.with(|v|v.contains(&marker)){label.clone()}else{format!("✓ {label}")}}}})
                }).collect::<Vec<_>>()}
            }}
            row(class="mail-contacts-controls"){
                Button(size=ButtonSize::Sm,disabled=Signal::derive_local({let count=members.len();move ||self.exclude.with(|v|v.len()>=count)}),
                    on:click=move |_|{let selected=members.iter().filter(|a|!self.exclude.with_untracked(|v|v.contains(&a.email))).cloned().collect::<Vec<_>>();self.insert(draft,field,input,&selected);}) {{text("mail-contacts-insert")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.close()) {{text("mail-file-cancel")}}
            }
        }})
    }
    pub(super) fn field(
        self,
        mail: Mailbox,
        key: &'static str,
        field: RwSignal<String, LocalStorage>,
        toggle: Option<RwSignal<bool>>,
    ) -> AnyView {
        let label = NodeRef::new();
        let input = if key == "mail-to" {
            mail.keys.recipient
        } else {
            NodeRef::new()
        };
        let draft = mail.draft;
        let base = draft.binding(field);
        let value = Binding::controlled(
            Signal::derive_local(move || field.get()),
            move |next: String| {
                if field.with_untracked(|v| v != &next) {
                    base.write(next.clone());
                    self.track(key, next, input);
                }
            },
        );
        AnyView::new(view! {column(class="mail-recipient-field-wrap"){
            row(class="mail-compose-row",on:key_down=move |event:&mut EventCx<'_,events::KeyDown>|{
                if !event.modifiers.held().is_empty() || mail.keys.composing.get_untracked(){return;}
                if !self.query.with_untracked(|q|q.as_ref().is_some_and(|q|q.field==key)){return;}
                if event.key.as_str()==Some("Escape"){event.prevent_default();event.stop_propagation();self.close();return;}
                if self.group.with_untracked(Option::is_some){return;}
                let rows=Self::items(self.query.get_untracked().as_ref(),&mail.contacts.directory.get_untracked(),key);if rows.is_empty(){return;}
                let i=self.cursor.get_untracked().min(rows.len()-1);
                match event.key.as_str(){
                    Some("ArrowDown")=>self.cursor.set((i+1)%rows.len()),Some("ArrowUp")=>self.cursor.set((i+rows.len()-1)%rows.len()),
                    Some("Enter")=>self.select(draft,field,input,rows[i].clone()),_=>return
                }event.prevent_default();event.stop_propagation();
            }){
                FieldLabel(node_ref=label,class="mail-compose-label",on:click=move |_|input.focus()) {{text(key)}}
                InputField(node_ref=input,compact=true,class="mail-compose-input",label=text(key),labelled_by=label,value=value,
                    placeholder=text("mail-compose-address-placeholder"),
                    on:focus_in=move |_|{if self.query.with_untracked(|q|q.as_ref().is_some_and(|q|q.field!=key)){self.close();}},
                    on:change=move|ev|value.write(ev.value.to_string()),disabled=Signal::derive_local(move||draft.loading.get())) {}
                {toggle.map(|expanded| {
                    let locked = Signal::derive_local(move || {
                        expanded.get()
                            && (!draft.form.cc.with(|s| s.trim().is_empty())
                                || !draft.form.bcc.with(|s| s.trim().is_empty()))
                    });
                    AnyView::new(view! {
                        Button(
                            size = ButtonSize::Sm,
                            variant = ButtonVariant::Ghost,
                            disabled = locked,
                            a11y:expanded = move || expanded.get(),
                            on:click = move |_| {
                                if !locked.get_untracked() {
                                    self.close();
                                    expanded.update(|v| *v = !*v);
                                }
                            },
                        ) {{text("mail-compose-cc-bcc")}}
                    })
                })}
            }
            {self.choices(mail,key,field,input)}
        }})
    }
}
