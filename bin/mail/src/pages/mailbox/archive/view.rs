use super::*;
use crate::widgets::collection::{self, MailListProps};
use gds::ui::{
    IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    list::ListRowProps,
    page::{ContentPageProps, PageNoticeProps, PageTableAreaProps},
};
use zgui::{
    reactive::{Memo, RenderEffect},
    view::{Scoped, focus_is_text_entry},
};

fn focus_when_visible(node: NodeRef, after: impl Fn() + 'static) {
    let size = node.observe_border_size();
    let effect = RenderEffect::new(move |done| {
        if done == Some(true) {
            return true;
        }
        if size.get().is_some_and(|b| b.height.0 > 0.) {
            node.focus();
            node.scroll_to(ScrollTarget::IntoView, ScrollBehavior::Instant);
            after();
            return true;
        }
        false
    });
    on_cleanup_local(move || drop(effect));
}

impl LocalFolders {
    fn reading(self, mail: Mailbox, items: Rc<Vec<Message>>) -> AnyView {
        let mut reader = Mailbox::new(
            items,
            mail.single_pane,
            mail.workspace,
            true,
            mail.profiles,
            super::super::WindowServices {
                ui: mail.ui,
                sync: mail.sync.shared(),
            },
        );
        reader.location = mail.location;
        reader.find_shortcut = mail.find_shortcut;
        reader.keys.composing = mail.keys.composing;
        reader.privacy = mail.privacy;
        reader.draft = mail.draft;
        reader.files = mail.files;
        reader.status = mail.status;
        reader.local_original = true;
        reader.showing_reader.set(true);
        let active = Memo::new(move |_| reader.key());
        let region = reader.keys.reader;
        focus_when_visible(region, || {});
        AnyView::new(
            view! {column(class="mail-reading-slot",node_ref=region,tabindex=Focus::Programmatic,
                a11y:role=Role::Region,a11y:label=text("mail-keys-reader"),a11y:description=text("mail-read-hint"),
                on:key_down=move|ev:&mut EventCx<'_,events::KeyDown>|{
                    if mail.subpage().is_some() || !ev.modifiers.is_empty() || reader.keys.composing.get_untracked()
                        || gds::ui::keytips::has_active_modal_scope() || focus_is_text_entry(){return}
                    match ev.key {
                        Key::Named(NamedKey::F7)=>reader.open_passages(),
                        Key::Named(NamedKey::F6|NamedKey::Escape)=>self.back_to_letter(),
                        _=>return,
                    }
                    ev.prevent_default();
                    ev.stop_propagation();
                }){
                row(class="mail-local-back"){Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::ArrowLeft,on:click=move |_|self.back_to_letter()) {{text("mail-local-back")}}}
                {move || reader.target.get().map(|url|AnyView::new(super::super::reader::link_bar(reader,reader.target,url)))}
                for key in move || [active.get()],key=|key:&super::super::PageKey|*key {{reader.page(key,active)}}
            }},
        )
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
        let row = NodeRef::new();
        if self
            .restore_focus
            .with_value(|target| target.as_ref() == Some(&letter.id))
        {
            focus_when_visible(row, move || self.restore_focus.set_value(None));
        }
        let open = move || {
            if !self.loading.get_untracked() {
                self.read(mail, letter.id.clone());
            }
        };
        let click = open.clone();
        AnyView::new(view! {
            ListRow(node_ref=row,class="mail-local-letter",attr:tabindex="0",a11y:role=zgui::vocab::Role::Button,
                a11y:label=subject.clone(),a11y:description=description.clone(),
                on:click=move |_|click(),
                on:key_down=move |ev: &mut EventCx<'_,events::KeyDown>|{
                    if ev.key==Key::Named(NamedKey::Enter) || ev.key.as_str()==Some(" ") {
                        ev.prevent_default();open();
                    }
                }) {
                column(class="mail-local-letter-summary"){
                    text(class="mail-local-letter-subject"){{subject}}
                    text(class="mail-local-letter-source"){{description}}
                }
                {(!letter.date.is_empty()).then(||view!{box(class="mail-local-letter-date"){{match mailparse::dateparse(&letter.date).ok().and_then(|s|chrono::DateTime::from_timestamp(s,0)){
                    Some(at)=>gds::ui::time::Timestamp::new(Some(at.into())).into_view(),
                    None=>AnyView::new(view!{text{{letter.date}}}),
                }}}})}
            }
        })
    }
    fn library(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            ContentPage {
                {self.header(mail)}
                {move || self.source.with(Option::is_some).then(|| view! {
                    row(class = "mail-local-tools") {
                        Button(size = ButtonSize::Sm, disabled = Signal::derive_local(move ||
                            self.busy.get() || self.loading.get() || self.selected.with(String::is_empty)),
                            on:click = move |_| self.capture_copy(mail, None)) {{text("mail-local-copy")}}
                        {move || self.trash(mail).map(|trash| view! {
                            Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline,
                                disabled = Signal::derive_local(move || self.busy.get() || self.loading.get() || self.selected.with(String::is_empty)),
                                on:click = move |_| self.capture_copy(mail, Some(trash.clone()))) {{text("mail-local-move")}}
                        }.into_view())}
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                            on:click = move |_| self.source.set(None)) {{text("mail-close")}}
                    }
                })}
                {move || (self.busy.get() && self.cancellable.get()).then(|| view! {
                    Button(size = ButtonSize::Sm, on:click = move |_| self.running.with_value(|r| r.store(false, Ordering::Release))) {{text("mail-file-cancel")}}
                }.into_view())}
                {move || self.notice.with(|s| !s.is_empty()).then(|| view! {
                    PageNotice(class = "mail-local-report", a11y:role = zgui::vocab::Role::Status) {{move || self.notice.get()}}
                }.into_view())}
                PageTableArea {
                    MailList {
                        {move || (!self.loading.get() && self.letters.with(Vec::is_empty)).then(|| {
                            let empty_library = self.folders.with(Vec::is_empty);
                            let action = empty_library.then(|| AnyView::new(view! {
                                Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline,
                                    on:click = move |_| mail.migration.show(mail)) {{text("mail-migration-title")}}
                            }));
                            let label = text(if empty_library { "mail-local-no-folders" } else { "mail-local-no-messages" });
                            collection::empty(IconName::Archive, label, action)
                        })}
                        {move || self.letters.get().into_iter().map(|letter| self.letter(mail, letter)).collect::<Vec<_>>()}
                    }
                }
                row(class = "mail-local-tools", class:mail-hidden = move || self.offset.get() == 0 && !self.more.get()) {
                    {move || (self.offset.get() > 0).then(|| view! {
                        Button(size = ButtonSize::Sm, on:click = move |_| self.reload(mail, self.selected.get_untracked(), self.offset.get_untracked().saturating_sub(50))) {{text("mail-newer")}}
                    }.into_view())}
                    {move || self.more.get().then(|| view! {
                        Button(size = ButtonSize::Sm, on:click = move |_| self.reload(mail, self.selected.get_untracked(), self.offset.get_untracked() + 50)) {{text("mail-older")}}
                    }.into_view())}
                }
            }
        })
    }

    pub(in crate::pages::mailbox) fn view(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            for _visible in move ||self.active(mail).then_some(()),key=|_:&()|() {
                {Scoped::new(move || {move || match self.document.get(){
                    Some(letter)=>self.reading(mail,letter.items),
                    None=>self.library(mail)
                }})}
            }
        })
    }
}
