use super::{commands::Task, *};
use gds::ui::{
    IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant},
};
use zgui::{reactive::Memo, view::Scoped};
use zgui_ui::InputProps;
use zgui_ui_primitives::Binding;

impl LocalFolders {
    fn tool(self, mail: Mailbox, task: Task) -> AnyView {
        let needs_folder = matches!(task, Task::Import | Task::Eml | Task::Mbox);
        AnyView::new(
            view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,
            disabled=Signal::derive_local(move ||self.busy.get() || self.loading.get() || needs_folder && self.selected.with(String::is_empty)),
            on:click=move |_|self.choose(mail,task)) {{text(task.label())}}},
        )
    }
    fn reading(self, mail: Mailbox, items: Rc<Vec<Message>>) -> AnyView {
        let mut reader = Mailbox::new(
            items,
            mail.renderer.get_value(),
            mail.single_pane,
            true,
            mail.profiles,
            mail.sync.shared(),
        );
        reader.find_shortcut = mail.find_shortcut;
        reader.privacy = mail.privacy;
        reader.draft = mail.draft;
        reader.files = mail.files;
        reader.status = mail.status;
        reader.local_original = true;
        reader.showing_reader.set(true);
        let active = Memo::new(move |_| reader.key());
        AnyView::new(view! {column(class="mail-reading-slot"){
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::ArrowLeft,on:click=move |_|self.document.set(None)) {{text("mail-local-back")}}
            {move || reader.target.get().map(|url|AnyView::new(super::super::reader::link_bar(reader,reader.target,url)))}
            for key in move || [active.get()],key=|key:&super::super::PageKey|*key {{reader.page(key,active)}}
        }})
    }
    fn library(self, mail: Mailbox) -> AnyView {
        let binding =
            Binding::controlled(Signal::derive_local(move || self.name.get()), move |s| {
                self.name.set(s)
            });
        AnyView::new(view! {column(class="mail-center"){
            column(class="mail-list-header"){
                text(class="mail-list-title") {{move ||{
                    let current=self.selected.get(); let title=text("mail-local-title");
                    self.folders.with(|all|all.iter().find(|f|f.id==current).map_or_else(||title.clone(),|f|format!("{title} · {}",f.name)))
                }}}
                text(class="mail-list-excerpt") {{text("mail-local-description")}}
                row(class="mail-local-tools"){
                    Input(class="mail-local-name",value=binding,label=text("mail-local-name"),placeholder=text("mail-local-name"))
                    Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move ||self.busy.get() || self.name.with(|s|s.trim().is_empty() || self.folders.with(|all|all.iter().any(|f|f.name==s.trim())))),on:click=move |_|self.create(mail)) {{text("mail-local-create")}}
                    {self.tool(mail,Task::Backup)} {self.tool(mail,Task::Restore)}
                }
            }
            scroll(class="mail-list-scroll"){column(class="mail-list-items"){
                row(class="mail-local-tools"){
                    {move ||self.folders.get().into_iter().map(|f|{
                        let label=format!("{} ({})",f.name,f.messages);let id=f.id;
                        let selected=id.clone();
                        AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,class:mail-local-selected=move ||self.selected.with(|s|s==&selected),on:click=move |_|self.reload(mail,id.clone(),0)) {{label}}})
                    }).collect::<Vec<_>>()}
                }
                {move ||self.selected.with(|s|!s.is_empty()).then(||view!{
                    row(class="mail-local-tools"){
                        {self.tool(mail,Task::Import)} {self.tool(mail,Task::Eml)} {self.tool(mail,Task::Mbox)}
                    }
                })}
                {move || self.source.with(Option::is_some).then(||view!{
                    row(class="mail-local-tools"){
                        Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move ||self.busy.get() || self.loading.get() || self.selected.with(String::is_empty)),on:click=move |_|self.capture_copy(mail,None)) {{text("mail-local-copy")}}
                        {move ||self.trash(mail).map(|trash|AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move ||self.busy.get() || self.loading.get() || self.selected.with(String::is_empty)),on:click=move |_|self.capture_copy(mail,Some(trash.clone()))) {{text("mail-local-move")}}}))}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.source.set(None)) {{text("mail-close")}}
                    }
                })}
                {move ||(self.busy.get() && self.cancellable.get()).then(||AnyView::new(view!{Button(size=ButtonSize::Sm,on:click=move |_|self.running.with_value(|r|r.store(false,Ordering::Release))) {{text("mail-file-cancel")}}}))}
                {move ||self.notice.with(|s|!s.is_empty()).then(||view!{text(class="mail-local-report",a11y:role=zgui::vocab::Role::Status) {{move ||self.notice.get()}}})}
                {move ||self.letters.get().into_iter().map(|l|{
                    let origin=text(if l.from_server{"mail-local-from-imap"}else{"mail-local-from-file"});
                    let details=[l.sender.as_str(),l.date.as_str(),origin.as_str(),l.source.as_str()].into_iter().filter(|v|!v.is_empty()).collect::<Vec<_>>().join(" · ");
                    let label=if l.subject.is_empty(){text("mail-no-subject")}else{l.subject};
                    AnyView::new(view!{column(class="mail-local-letter"){
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move ||self.loading.get()),on:click=move |_|self.read(mail,l.id.clone())) {{label}}
                        text(class="mail-list-excerpt") {{details}}
                    }})
                }).collect::<Vec<_>>()}
                row(class="mail-local-tools"){
                    {move ||(self.offset.get()>0).then(||AnyView::new(view!{Button(size=ButtonSize::Sm,on:click=move |_|self.reload(mail,self.selected.get_untracked(),self.offset.get_untracked().saturating_sub(50))) {{text("mail-newer")}}}))}
                    {move ||self.more.get().then(||AnyView::new(view!{Button(size=ButtonSize::Sm,on:click=move |_|self.reload(mail,self.selected.get_untracked(),self.offset.get_untracked()+50)) {{text("mail-older")}}}))}
                }
            }}
        }})
    }
    pub(in crate::pages::mailbox) fn view(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            for _visible in move ||self.active(mail).then_some(()),key=|_:&()|() {
                {Scoped::new(move || {move || match self.document.get(){
                    Some(items)=>self.reading(mail,items),
                    None=>self.library(mail)
                }})}
            }
        })
    }
}
