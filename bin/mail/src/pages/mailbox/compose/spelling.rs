use super::{Mailbox, editor::Editor, text};
use crate::{
    entities::spelling::Word,
    features::spelling::{self, Action, Miss, Review},
};
use gds::ui::{
    FormFieldProps, IconName, SelectFieldProps, SelectOption,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
    field::InputFieldProps,
};
use std::rc::Rc;
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

#[derive(Clone, Copy)]
pub(super) struct Checker {
    editor: Editor,
    mail: Mailbox,
    open: RwSignal<bool, LocalStorage>,
    result: RwSignal<Option<Rc<Review>>, LocalStorage>,
    serial: RwSignal<u64>,
    busy: RwSignal<bool>,
    unavailable: Signal<bool, LocalStorage>,
    error: RwSignal<String>,
    managing: RwSignal<bool>,
    index: RwSignal<usize>,
}
impl Checker {
    pub fn new(mail: Mailbox, editor: Editor) -> Self {
        let busy = RwSignal::new(false);
        Self {
            editor,
            mail,
            open: RwSignal::new_local(false),
            result: RwSignal::new_local(None),
            serial: RwSignal::new(0),
            busy,
            unavailable: Signal::derive_local(move || {
                editor.draft.loading.get() || editor.draft.sending.get() || busy.get()
            }),
            error: RwSignal::new(String::new()),
            managing: RwSignal::new(false),
            index: RwSignal::new(0),
        }
    }
    fn load(self, action: Action) {
        self.serial.update(|n| *n += 1);
        let serial = self.serial.get_untracked();
        let body = self.editor.draft.form.body.get_untracked();
        self.busy.set(true);
        self.error.set(String::new());
        self.mail.tasks.run_blocking(
            "Check draft spelling locally",
            move || spelling::review(body, action),
            move |result| {
                if self.serial.try_get_untracked() != Some(serial) {
                    return;
                }
                self.busy.set(false);
                match result {
                    Ok(view)
                        if self.open.get_untracked()
                            && self
                                .editor
                                .draft
                                .form
                                .body
                                .with_untracked(|body| *body != view.body) =>
                    {
                        self.load(Action::Read);
                    }
                    Ok(view) => {
                        self.index.set(0);
                        self.result.set(Some(Rc::new(view)));
                    }
                    Err(e) => {
                        self.result.set(None);
                        self.error
                            .set(format!("{} · {e:#}", text("mail-spell-error")));
                    }
                }
            },
        );
    }
    pub(super) fn unavailable(self) -> bool {
        self.unavailable.get()
    }
    pub(super) fn show(self) {
        if self.unavailable.get_untracked() {
            return;
        }
        self.managing.set(false);
        self.open.set(true);
        self.result.set(None);
        self.load(Action::Read);
    }
    pub fn launcher(self) -> AnyView {
        AnyView::new(
            view! {Button(icon=IconName::SpellCheck,size=ButtonSize::Sm,variant=ButtonVariant::Ghost,
            disabled=Signal::derive_local(move||self.unavailable()),
            on:click=move |_|self.show()){{text("mail-spell")}}},
        )
    }
    pub fn dialog(self) -> AnyView {
        AnyView::new(view! {ModalDialog(open=self.open,size=DialogSize::Md){
            column(class="mail-template-sheet"){
                DialogTitle {{text("mail-spell")}}
                {move||self.busy.get().then(||view!{text(a11y:role=Role::Status){{text("mail-spell-checking")}}})}
                {move||self.error.with(|e|(!e.is_empty()).then(||view!{column{
                    text(a11y:role=Role::Alert){{e.clone()}}
                    Button(size=ButtonSize::Sm,on:click=move |_|self.load(Action::Read)){{text("mail-spell-recheck")}}
                }}))}
                {move||self.result.get().map(|r|self.controls(r))}
            }
        }})
    }
    fn controls(self, review: Rc<Review>) -> AnyView {
        if review.languages.is_empty() {
            return AnyView::new(view! {column(class="mail-template-pane"){
                text{{text("mail-spell-no-dictionaries")}}
                Button(size=ButtonSize::Sm,on:click=move |_|self.load(Action::Read)){{text("mail-spell-recheck")}}
            }});
        }
        let selected = review.settings.language.clone();
        let settings = review.settings.clone();
        let available = review.languages.contains(&selected);
        let choices = review.languages.clone();
        let language = Binding::controlled(Signal::stored_local(selected), move |name| {
            let mut next = settings.clone();
            next.language = name;
            self.load(Action::Configure(next));
        });
        let quotes = review.settings.clone();
        let code = review.settings.clone();
        let lang_label = NodeRef::new();
        let lang_options: Vec<SelectOption> = choices
            .into_iter()
            .map(|lang| SelectOption::new(lang.clone(), lang))
            .collect();
        AnyView::new(view! {column(class="mail-template-pane"){
            FormField(label = text("mail-spell-language"), label_ref = lang_label) {
                SelectField(
                    value = language,
                    options = lang_options,
                    disabled = Signal::derive_local(move || self.busy.get()),
                    labelled_by = lang_label,
                    label = text("mail-spell-language"),
                )
            }
            row(class="mail-template-actions"){
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,toggled=Signal::stored_local(quotes.skip_quotes),
                    disabled=Signal::derive_local(move||self.busy.get()),on:click=move |_|{
                        let mut s=quotes.clone();s.skip_quotes = !s.skip_quotes;self.load(Action::Configure(s));
                    }){{text("mail-spell-skip-quotes")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,toggled=Signal::stored_local(code.skip_code),
                    disabled=Signal::derive_local(move||self.busy.get()),on:click=move |_|{
                        let mut s=code.clone();s.skip_code = !s.skip_code;self.load(Action::Configure(s));
                    }){{text("mail-spell-skip-code")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,toggled=Signal::derive_local(move||self.managing.get()),
                    on:click=move |_|self.managing.update(|m| *m = !*m)){{text("mail-spell-wordbook")}}
            }
            {move||if self.managing.get(){
                self.wordbook(&review)
            } else if !available{
                AnyView::new(view!{text(a11y:role=Role::Status){{text("mail-spell-missing")}}})
            }else if let Some(issue)=review.issues.get(self.index.get()){
                self.issue_view(Rc::clone(&review),issue)
            }else{
                AnyView::new(view!{text(a11y:role=Role::Status){{text("mail-spell-done")}}})
            }}
        }})
    }
    fn wordbook(self, review: &Review) -> AnyView {
        let language = review.settings.language.clone();
        let words = review.words.clone();
        AnyView::new(view! {column(class="mail-template-pane"){
            {words.is_empty().then(||view!{text{{text("mail-spell-words-empty")}}})}
            {words.into_iter().map(|word|{
                let lang=language.clone();
                let display=word.text.clone();
                let kind=text(if word.ignored{"mail-spell-ignored"}else{"mail-spell-personal"});
                view!{row(class="mail-template-actions"){
                    text{{format!("{display} · {kind}")}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.busy.get()),
                        on:click=move |_|self.load(Action::Forget(lang.clone(),word.text.clone()))){{text("mail-spell-forget")}}
                }}.into_view()
            }).collect::<Vec<_>>()}
        }})
    }
    fn issue_view(self, review: Rc<Review>, issue: &Miss) -> AnyView {
        let word = issue.word.clone();
        let target = issue.clone();
        let language = review.settings.language.clone();
        let context = review.context(issue);
        let choices = issue.suggestions.clone();
        let replacement = RwSignal::new_local(choices.first().cloned().unwrap_or_default());
        let position = gds::t_untracked!(
            "mail-spell-position",
            word = word.clone(),
            position = (self.index.get_untracked() + 1) as i64,
            total = review.issues.len() as i64
        );
        let last = review.issues.len() - 1;
        let remember = move |ignored| {
            self.load(Action::Remember(
                language.clone(),
                Word {
                    text: word.clone(),
                    ignored,
                },
            ))
        };
        let add = remember.clone();
        AnyView::new(view! {column(class="mail-template-pane"){
            text(class="mail-template-heading"){{position}}
            text(class="mail-spell-context"){{context}}
            row(class="mail-template-actions"){
                {choices.into_iter().map(|suggestion|{
                    let shown=suggestion.clone();view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,
                        on:click=move |_|replacement.set(suggestion.clone())){{shown}}}.into_view()
                }).collect::<Vec<_>>()}
            }
            InputField(label=text("mail-spell-replacement"),placeholder=text("mail-spell-replacement"),value=replacement)
            row(class="mail-template-actions"){
                Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||self.busy.get() || replacement.with(String::is_empty)),
                    on:click=move |_|{
                        let range = self.editor.draft.form.body.with_untracked(|current| review.replacement_range(current, &target));
                        if let Some(range) = range {
                            self.editor.replace(range, replacement.get_untracked(), false);
                        }
                        self.load(Action::Read);
                    }){{text("mail-spell-replace")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.busy.get()),
                    on:click=move |_|remember(true)){{text("mail-spell-ignore")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.busy.get()),
                    on:click=move |_|add(false)){{text("mail-spell-add")}}
            }
            row(class="mail-template-actions"){
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.busy.get() || self.index.get()==0),
                    on:click=move |_|self.index.update(|i|*i=i.saturating_sub(1))){{text("mail-spell-prev")}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.busy.get() || self.index.get()>=last),
                    on:click=move |_|self.index.update(|i|*i=(*i+1).min(last))){{text("mail-spell-next")}}
            }
        }})
    }
}
