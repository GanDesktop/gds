//! The reader and composer stay mounted while a window-local page covers the mailbox.
use super::{Mailbox, Subpage, welcome};
use crate::pages::mailbox::{PageKey, reader};
use gds::{
    i18n::text_untracked as text,
    ui::{ResizableHandleProps, ResizablePanelGroupProps, ResizablePanelProps},
};
use zgui::{
    prelude::*,
    reactive::{Memo, UnsyncCallback},
    view::Scoped,
};

pub(super) fn pages(
    mail: Mailbox,
    local: bool,
    welcome: bool,
    split: Signal<bool, LocalStorage>,
    can_split: Signal<bool, LocalStorage>,
) -> AnyView {
    let active = Memo::new(move |_| mail.key());
    let reading_alone = Memo::new(move |_| {
        mail.single_pane.get() && mail.reader.showing_reader.get() && mail.has_matches()
    });
    let standalone_list =
        Signal::derive_local(move || mail.single_pane.get() || !mail.has_matches());
    AnyView::new(view! {
        column(class="mail-page-stack") {
            for _settings in move || mail.location.contains(Subpage::Settings).then_some(()), key=|_:&()| () {
                column(class="mail-page-stack",class:mail-hidden=move || mail.subpage() != Some(Subpage::Settings), a11y:hidden=move || mail.subpage() != Some(Subpage::Settings)) {
                    {Scoped::new(move || mail.workspace.content(mail))}
                }
            }
            for _contacts in move || mail.location.contains(Subpage::Contacts).then_some(()), key=|_:&()| () {
                column(class="mail-page-stack",class:mail-hidden=move || mail.subpage()!=Some(Subpage::Contacts), a11y:hidden=move || mail.subpage()!=Some(Subpage::Contacts)) {
                    {Scoped::new(move ||mail.contacts.page(mail))}
                }
            }
            for _help in move || (mail.subpage() == Some(Subpage::Help)).then_some(()), key=|_:&()| () {
                {Scoped::new(move || mail.guide.content(mail))}
            }
            for _migration in move || (mail.subpage() == Some(Subpage::Migration)).then_some(()), key=|_:&()| () {
                {Scoped::new(move || mail.migration.subpage(mail))}
            }
            column(class="mail-page-stack",class:mail-hidden=move || mail.subpage().is_some(), a11y:hidden=move || mail.subpage().is_some()) {
                {mail.archive.view(mail)}
                {mail.search.view(mail)}
                {mail.conversations.view(mail)}
                column(class = "mail-center", class:mail-hidden = move || mail.archive.active(mail) || mail.search.is_open() || mail.conversations.is_open()) {
                    {move || (welcome && !mail.draft.visible.get()).then(|| welcome::page(mail))}
                    ResizablePanelGroup(on_change=UnsyncCallback::new(move |sizes:Vec<f64>|{
                            if let Some(first)=sizes.first() && can_split.get_untracked() && split.get_untracked(){
                                mail.workspace.panel_size(mail,*first);
                            }
                        }),class = "mail-panes",
                        attr:data-single = move || standalone_list.get().then(|| String::from("true")),
                        class:mail-hidden = move || welcome || mail.draft.visible.get()) {
                        ResizablePanel(default_size = f64::from(mail.workspace.layout.get_untracked().pane), min_size = 32., max_size = 56., class = "mail-list-slot",
                            class:mail-hidden = move || reading_alone.get()) {
                            for table in move || (!reading_alone.get()).then(|| mail.single_pane.get() && can_split.get()), key = |table: &bool| *table {
                                column(class = if table {"mail-list-surface mail-list-table"} else {"mail-list-surface"}) {
                                    {mail.folder_header(local)}
                                    {mail.list(local,table)}
                                }
                            }
                        }
                        ResizableHandle(label = text("mail-resize-panes"), class = "mail-pane-divider",
                            class:mail-hidden = move || standalone_list.get())
                        ResizablePanel(default_size = f64::from(100-mail.workspace.layout.get_untracked().pane), class = "mail-reading-slot",
                            class:mail-hidden = move || !mail.has_matches() || (mail.single_pane.get() && !mail.reader.showing_reader.get())) {
                            column(class="mail-reader-content",node_ref=mail.keys.reader,tabindex=Focus::Programmatic,
                                a11y:role=Role::Region,a11y:label=text("mail-keys-reader"),a11y:description=text("mail-read-hint")) {
                                {move || mail.reader.target.get().filter(|_| !mail.draft.visible.get()).map(|url| AnyView::new(reader::link_bar(mail.reader, url, mail.status, move |url| mail.follow_link(url))))}
                                for key in move || mail.has_matches().then(|| active.get()), key = |key: &PageKey| *key {
                                    {mail.page(key, active)}
                                }
                            }
                        }
                    }
                    {move || mail.draft.visible.get().then(|| mail.draft.view(mail))}
                }
            }
        }
    })
}
