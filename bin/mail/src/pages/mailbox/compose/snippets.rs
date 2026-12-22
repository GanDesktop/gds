//! Per-editor template picker. The draft keeps a snapshot of the inserted text.
use super::{Draft, Mailbox, editor::Editor, text};
use crate::{
    entities::snippet::Snippet,
    features::{draft::text::selection, snippets},
};
use gds::ui::{
    FormFieldProps, IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
    field::{InputFieldProps, TextareaFieldProps},
};
use std::{collections::BTreeMap, ops::Range};
use zgui::{prelude::*, reactive::StoredValue};
use zgui_ui_primitives::Binding;

#[derive(Clone)]
enum Page {
    Library,
    Fill(Snippet),
    Edit(Snippet),
    Remove(Snippet),
}
enum Change {
    Read,
    Save(Snippet),
    Delete(Snippet),
}

#[derive(Clone, Copy)]
pub(super) struct Picker {
    editor: Editor,
    draft: Draft,
    mail: Mailbox,
    open: RwSignal<bool>,
    page: RwSignal<Page, LocalStorage>,
    list: RwSignal<Vec<Snippet>, LocalStorage>,
    title: RwSignal<String, LocalStorage>,
    body: RwSignal<String, LocalStorage>,
    values: RwSignal<BTreeMap<String, String>, LocalStorage>,
    range: StoredValue<Range<usize>, LocalStorage>,
    busy: RwSignal<bool>,
    request: RwSignal<u64>,
    notice: RwSignal<String>,
}

impl Picker {
    pub(super) fn new(draft: Draft, mail: Mailbox, editor: Editor) -> Self {
        Self {
            editor,
            draft,
            mail,
            open: RwSignal::new(false),
            page: RwSignal::new_local(Page::Library),
            list: RwSignal::new_local(Vec::new()),
            title: RwSignal::new_local(String::new()),
            body: RwSignal::new_local(String::new()),
            values: RwSignal::new_local(BTreeMap::new()),
            range: StoredValue::new_local(0..0),
            busy: RwSignal::new(false),
            request: RwSignal::new(0),
            notice: RwSignal::new(String::new()),
        }
    }
    pub(super) fn unavailable(self) -> bool {
        self.busy.get() || self.draft.loading.get() || self.draft.sending.get()
    }
    pub(super) fn show(self) {
        if self.unavailable() {
            return;
        }
        self.range.set_value(
            self.draft
                .form
                .body
                .with_untracked(|s| selection(s, self.editor.node.selection())),
        );
        self.page.set(Page::Library);
        self.list.set(vec![]);
        self.open.set(true);
        self.update(Change::Read);
    }
    fn update(self, change: Change) {
        let account = self.draft.account.get_value();
        self.request.update(|n| *n += 1);
        let request = self.request.get_untracked();
        self.busy.set(true);
        self.notice.set(String::new());
        self.mail.tasks.run_blocking(
            "Read or update message templates",
            move || {
                let book = snippets::library(&account)?;
                match change {
                    Change::Read => {}
                    Change::Save(s) => book.save(&s)?,
                    Change::Delete(s) => book.delete(&s)?,
                }
                book.list()
            },
            move |result| {
                if self.request.try_get_untracked() != Some(request) {
                    return;
                }
                self.busy.set(false);
                match result {
                    Ok(list) => {
                        self.list.set(list);
                        self.page.set(Page::Library);
                    }
                    Err(e) => self
                        .notice
                        .set(format!("{} · {e:#}", text("mail-template-error"))),
                }
            },
        );
    }
    fn edit(self, item: Snippet) {
        self.title.set(item.title.clone());
        self.body.set(item.body.clone());
        self.notice.set(String::new());
        self.page.set(Page::Edit(item));
    }
    fn fill(self, item: Snippet) {
        self.values.set(BTreeMap::new());
        self.page.set(Page::Fill(item));
    }
    fn insert(self, pattern: &str) {
        let value = self.values.with_untracked(|v| snippets::fill(pattern, v));
        self.open.set(false);
        self.editor.replace(self.range.get_value(), value, true);
    }
    pub(super) fn launcher(self) -> AnyView {
        AnyView::new(
            view! { Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::FileText,
            disabled=Signal::derive_local(move||self.unavailable()),
            on:click=move |_|self.show()) {{text("mail-templates")}} },
        )
    }
    pub(super) fn dialog(self) -> AnyView {
        let open = Binding::controlled(Signal::derive_local(move || self.open.get()), move |v| {
            self.open.set(v)
        });
        AnyView::new(view! {ModalDialog(open=open,size=DialogSize::Md){
            column(class="mail-template-sheet"){
                DialogTitle {{text("mail-templates")}}
                {move||self.notice.with(|s|(!s.is_empty()).then(||view!{text(a11y:role=Role::Alert){{s.clone()}}}))}
                {move||match self.page.get(){
                    Page::Library=>self.library_view(),
                    Page::Fill(item)=>self.fill_view(item),
                    Page::Edit(item)=>self.edit_view(item),
                    Page::Remove(item)=>self.remove_view(item),
                }}
            }
        }})
    }

    fn library_view(self) -> AnyView {
        AnyView::new(view! {column(class="mail-template-pane"){
            {move||self.list.with(|items|items.iter().cloned().map(|item| {
                let title=item.title.clone();
                view! {Button(class="mail-template-entry",size=ButtonSize::Sm,variant=ButtonVariant::Outline,
                    on:click=move |_|self.fill(item.clone())){{title}}}.into_view()
            }).collect::<Vec<_>>())}
            {move||(!self.busy.get() && self.list.with(Vec::is_empty)).then(||view!{text(class="mail-compose-hint"){{text("mail-template-empty")}}})}
            row(class="mail-template-actions") {
                Button(size=ButtonSize::Sm,icon=IconName::Plus,disabled=Signal::derive_local(move||self.busy.get()),
                    on:click=move |_|{
                        let selected=self.draft.form.body.with_untracked(|s|s.get(self.range.get_value()).unwrap_or_default().to_owned());
                        self.edit(Snippet::new(selected));
                    }){{text("mail-template-new")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.open.set(false)){{text("mail-close")}}
            }
        }})
    }
    fn fill_view(self, item: Snippet) -> AnyView {
        let edit = item.clone();
        let remove = item.clone();
        let pattern = item.body.clone();
        let names = snippets::names(&pattern);
        let has_slots = !names.is_empty();
        AnyView::new(view! {column(class="mail-template-pane"){
            text(class="mail-template-heading"){{item.title}}
            {has_slots.then(||view!{text(class="mail-compose-hint"){{text("mail-template-fill-hint")}}})}
            {names.into_iter().map(|name|{
                let key=name.clone();let update=name.clone();
                let input = NodeRef::new();
                let label_ref = NodeRef::new();
                let value=Binding::controlled(Signal::derive_local(move||self.values.with(|values|values.get(&key).cloned().unwrap_or_default())),
                    move|value|self.values.update(|values|{values.insert(update.clone(),value);}));
                view!{
                    FormField(
                        label = name.clone(),
                        label_ref = label_ref,
                        for_control = input,
                        class = "mail-template-field",
                    ) {
                        InputField(node_ref = input, labelled_by = label_ref, label = name, value = value)
                    }
                }.into_view()
            }).collect::<Vec<_>>()}
            text(class="mail-template-preview"){{move||self.values.with(|v|snippets::fill(&pattern,v))}}
            row(class="mail-template-actions"){
                Button(size=ButtonSize::Sm,on:click=move |_|self.insert(&item.body)){{text("mail-template-insert")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.edit(edit.clone())){{text("mail-template-edit")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.page.set(Page::Remove(remove.clone()))){{text("mail-template-delete")}}
                {self.back()}
            }
        }})
    }
    fn edit_view(self, item: Snippet) -> AnyView {
        let name_input = NodeRef::new();
        let name_label = NodeRef::new();
        let body_input = NodeRef::new();
        let body_label = NodeRef::new();
        AnyView::new(view! {column(class="mail-template-pane"){
            FormField(
                label = text("mail-template-name"),
                label_ref = name_label,
                for_control = name_input,
                class = "mail-template-field",
            ) {
                InputField(
                    node_ref = name_input,
                    labelled_by = name_label,
                    label = text("mail-template-name"),
                    value = self.title,
                    disabled = Signal::derive_local(move || self.busy.get()),
                )
            }
            FormField(
                label = text("mail-template-text"),
                label_ref = body_label,
                for_control = body_input,
                class = "mail-template-field",
            ) {
                TextareaField(
                    node_ref = body_input,
                    labelled_by = body_label,
                    class = "mail-template-editor",
                    label = text("mail-template-text"),
                    value = self.body,
                    disabled = Signal::derive_local(move || self.busy.get()),
                )
            }
            text(class="mail-compose-hint"){{text("mail-template-edit-hint")}}
            row(class="mail-template-actions"){
                Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||self.busy.get() || self.title.with(|s|s.trim().is_empty()) || self.body.with(|s|s.trim().is_empty())),
                    on:click=move |_|{
                        let mut saved=item.clone();saved.title=self.title.get_untracked();saved.body=self.body.get_untracked();
                        self.update(Change::Save(saved));
                    }){{text("mail-template-save")}}
                {self.back()}
            }
        }})
    }
    fn remove_view(self, item: Snippet) -> AnyView {
        let prompt = gds::t_untracked!("mail-template-remove-confirm", name = item.title.clone());
        AnyView::new(view! {column(class="mail-template-pane"){
            text{{prompt}}
            row(class="mail-template-actions"){
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Destructive,disabled=Signal::derive_local(move||self.busy.get()),on:click=move |_|self.update(Change::Delete(item.clone()))){{text("mail-template-delete")}}
                {self.back()}
            }
        }})
    }
    fn back(self) -> AnyView {
        AnyView::new(
            view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.busy.get()),
            on:click=move |_|{self.notice.set(String::new());self.page.set(Page::Library);}){{text("mail-template-back")}}},
        )
    }
}
