use super::*;
use gds::ui::{
    IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant},
};
use zgui::{reactive::Memo, view::Scoped};

impl LocalFolders {
    fn reading(self, mail: Mailbox, items: Rc<Vec<Message>>) -> AnyView {
        let mut reader = Mailbox::new(
            items,
            mail.renderer.get_value(),
            mail.single_pane,
            mail.workspace,
            true,
            mail.profiles,
            mail.sync.shared(),
        );
        reader.find_shortcut = mail.find_shortcut;
        reader.keys.composing = mail.keys.composing;
        reader.privacy = mail.privacy;
        reader.draft = mail.draft;
        reader.files = mail.files;
        reader.status = mail.status;
        reader.local_original = true;
        reader.showing_reader.set(true);
        let active = Memo::new(move |_| reader.key());
        AnyView::new(view! {column(class="mail-reading-slot"){
            row(class="mail-local-back"){Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::ArrowLeft,on:click=move |_|self.document.set(None)) {{text("mail-local-back")}}}
            {move || reader.target.get().map(|url|AnyView::new(super::super::reader::link_bar(reader,reader.target,url)))}
            for key in move || [active.get()],key=|key:&super::super::PageKey|*key {{reader.page(key,active)}}
        }})
    }
    fn letter(self, mail: Mailbox, letter: Letter) -> AnyView {
        let origin = text(if letter.from_pop3 {
            "mail-pop-origin"
        } else if letter.from_server {
            "mail-local-from-imap"
        } else {
            "mail-local-from-file"
        });
        let subject = if letter.subject.is_empty() {
            text("mail-no-subject")
        } else {
            letter.subject
        };
        let description = [letter.sender.as_str(), &origin, &letter.source]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let open = move || {
            if !self.loading.get_untracked() {
                self.read(mail, letter.id.clone());
            }
        };
        let click = open.clone();
        AnyView::new(view! {
            row(class="mail-list-row mail-local-letter",tabindex=Focus::Sequential,a11y:role=zgui::vocab::Role::Button,
                a11y:label=subject.clone(),a11y:description=description.clone(),
                on:click=move |_|click(),
                on:key_down=move |ev: &mut EventCx<'_,events::KeyDown>|{
                    if ev.key==Key::Named(NamedKey::Enter) || ev.key.as_str()==Some(" ") {
                        ev.prevent_default();open();
                    }
                }) {
                column(class="mail-row-fields"){
                    text(class="mail-list-subject"){{subject}}
                    text(class="mail-list-from"){{description}}
                }
                {(!letter.date.is_empty()).then(||view!{box(class="mail-local-letter-date"){{match mailparse::dateparse(&letter.date).ok().and_then(|s|chrono::DateTime::from_timestamp(s,0)){
                    Some(at)=>gds::ui::time::Timestamp::new(Some(at.into())).into_view(),
                    None=>AnyView::new(view!{text{{letter.date}}}),
                }}}})}
            }
        })
    }
    fn library(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {column(class="mail-center"){
            {self.header(mail)}
            scroll(class="mail-list-scroll"){column(class="mail-list-items"){
                {move || self.source.with(Option::is_some).then(||view!{
                    row(class="mail-local-tools"){
                        Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move ||self.busy.get() || self.loading.get() || self.selected.with(String::is_empty)),on:click=move |_|self.capture_copy(mail,None)) {{text("mail-local-copy")}}
                        {move ||self.trash(mail).map(|trash|AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move ||self.busy.get() || self.loading.get() || self.selected.with(String::is_empty)),on:click=move |_|self.capture_copy(mail,Some(trash.clone()))) {{text("mail-local-move")}}}))}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.source.set(None)) {{text("mail-close")}}
                    }
                })}
                {move ||(self.busy.get() && self.cancellable.get()).then(||AnyView::new(view!{Button(size=ButtonSize::Sm,on:click=move |_|self.running.with_value(|r|r.store(false,Ordering::Release))) {{text("mail-file-cancel")}}}))}
                {move ||self.notice.with(|s|!s.is_empty()).then(||view!{text(class="mail-local-report",a11y:role=zgui::vocab::Role::Status) {{move ||self.notice.get()}}})}
                {move ||(!self.loading.get() && self.letters.with(Vec::is_empty)).then(|| {
                    let empty_library = self.folders.with(Vec::is_empty);
                    view! {column(class="mail-list-empty mail-local-empty"){
                        text {{text(if empty_library {"mail-local-no-folders"} else {"mail-local-no-messages"})}}
                        {empty_library.then(||view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,
                            on:click=move |_|mail.migration.show(mail)){{text("mail-migration-title")}}}.into_view())}
                    }}
                })}
                {move || self.letters.get().into_iter().map(|letter|self.letter(mail,letter)).collect::<Vec<_>>()}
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
