//! Threaded navigation across cached folders of the current account.
mod rows;
use super::{Mailbox, document::preview::Preview};
use crate::widgets::collection::{self, MailListProps};
use crate::{
    entities::inbox::conversation::{Location, OptionKind, Summary, Thread},
    features::conversations::{self, Lookup},
};
use gds::{
    i18n::text_untracked as text,
    ui::{
        button::{ButtonProps, ButtonSize, ButtonVariant, IconButtonProps},
        icon::IconName,
        page::{
            ContentPageProps, PageActionsProps, PageHeaderProps, PageNoticeProps,
            PageTableAreaProps, PageTitleProps,
        },
    },
};
use std::{collections::HashSet, rc::Rc};
use zgui::{
    prelude::*,
    reactive::{RenderEffect, on_cleanup_local},
};

#[derive(Clone, Copy)]
pub(super) struct Conversations {
    open: RwSignal<bool>,
    account: RwSignal<String>,
    request: RwSignal<u64>,
    busy: RwSignal<bool>,
    notice: RwSignal<String>,
    lookup: RwSignal<Option<Lookup>, LocalStorage>,
    detail: RwSignal<Option<Rc<Thread>>, LocalStorage>,
    watched: RwSignal<Vec<Summary>, LocalStorage>,
    collapsed: RwSignal<HashSet<String>, LocalStorage>,
    from_watched: RwSignal<bool>,
    visible_rows: RwSignal<usize>,
}

impl Conversations {
    pub(super) fn new() -> Self {
        Self {
            open: RwSignal::new(false),
            account: RwSignal::new(String::new()),
            request: RwSignal::new(0),
            busy: RwSignal::new(false),
            notice: RwSignal::new(String::new()),
            lookup: RwSignal::new_local(None),
            detail: RwSignal::new_local(None),
            watched: RwSignal::new_local(Vec::new()),
            collapsed: RwSignal::new_local(HashSet::new()),
            from_watched: RwSignal::new(false),
            visible_rows: RwSignal::new(50),
        }
    }
    pub(super) fn is_open(self) -> bool {
        self.open.get()
    }
    pub(super) fn in_watched(self) -> bool {
        self.open.get() && self.from_watched.get()
    }
    pub(super) fn is_open_untracked(self) -> bool {
        self.open.get_untracked()
    }
    pub(super) fn close(self) {
        self.request.update(|v| *v += 1);
        self.open.set(false);
        self.detail.set(None);
        self.lookup.set(None);
        self.busy.set(false);
    }
    fn begin(self, mail: Mailbox) -> bool {
        mail.archive.close();
        let account = match mail.account.with_value(|a| a.incoming_key()) {
            Ok(a) => a,
            Err(e) => {
                mail.status.set(e.to_string());
                return false;
            }
        };
        mail.search.close();
        mail.close_subpage();
        mail.draft.visible.set(false);
        mail.reader.target.set(None);
        self.account.set(account);
        self.collapsed.set(HashSet::new());
        self.open.set(true);
        true
    }
    pub(super) fn notify_new(self, mail: Mailbox) {
        let Ok(account) = mail.account.with_value(|a| a.incoming_key()) else {
            return;
        };
        self.notify_account(mail, account);
    }
    pub(super) fn notify_account(self, mail: Mailbox, account: String) {
        mail.tasks.run_blocking(
            "Check new replies to watched conversations",
            move || conversations::notices(&account),
            move |result| {
                if let Ok(topics) = result
                    && !topics.is_empty()
                {
                    use gds::ui::notifications::{Level, Report};
                    let summary =
                        gds::t_untracked!("mail-thread-notification", count = topics.len() as i64);
                    Report::new(Level::Info, summary)
                        .details(topics.into_iter().filter(|s| !s.is_empty()))
                        .show();
                }
            },
        );
    }
    pub(super) fn show_current(self, mail: Mailbox) {
        let id = mail.reader.messages.with_untracked(|messages| {
            messages
                .get(mail.reader.selected.get_untracked())
                .and_then(|m| m.remote_id)
        });
        let Some((epoch, uid)) = id else { return };
        if !self.begin(mail) {
            return;
        }
        self.from_watched.set(false);
        self.open_thread(
            mail,
            Lookup::Location(Location {
                folder: mail.folder.active.get_untracked(),
                epoch,
                uid,
            }),
        );
    }
    pub(super) fn show_watched(self, mail: Mailbox) {
        if !self.begin(mail) {
            return;
        }
        self.from_watched.set(true);
        self.lookup.set(None);
        self.detail.set(None);
        self.refresh(mail);
    }
    fn open_thread(self, mail: Mailbox, target: Lookup) {
        self.visible_rows.set(50);
        self.lookup.set(Some(target));
        self.detail.set(None);
        self.collapsed.set(HashSet::new());
        self.refresh(mail);
    }
    fn run<T: Send + 'static>(
        self,
        mail: Mailbox,
        work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(T) + 'static,
    ) {
        let id = self.request.get_untracked().wrapping_add(1);
        self.request.set(id);
        self.busy.set(true);
        self.notice.set(String::new());
        mail.tasks
            .run_blocking("Read conversation headers", work, move |result| {
                if self.request.try_get_untracked() != Some(id)
                    || self.open.try_get_untracked() != Some(true)
                {
                    return;
                }
                self.busy.set(false);
                match result {
                    Ok(v) => done(v),
                    Err(e) => self.notice.set(format!("{e:#}")),
                }
            });
    }
    fn refresh(self, mail: Mailbox) {
        let account = self.account.get_untracked();
        if let Some(target) = self.lookup.get_untracked() {
            let baseline = self
                .detail
                .with_untracked(|t| t.as_ref().map(|s| s.baseline));
            self.run(
                mail,
                move || conversations::read(&account, &target, baseline),
                move |thread| self.detail.set(Some(Rc::new(thread))),
            );
        } else {
            self.run(
                mail,
                move || conversations::watched(&account),
                move |summaries| self.watched.set(summaries),
            );
        }
    }
    fn option(self, mail: Mailbox, kind: OptionKind, enabled: bool) {
        let Some(thread) = self.detail.get_untracked() else {
            return;
        };
        let node = thread.summary.anchor.clone();
        let account = self.account.get_untracked();
        let baseline = thread.baseline;
        self.run(
            mail,
            move || conversations::setting(&account, &node, kind, enabled, baseline),
            move |thread| self.detail.set(Some(Rc::new(thread))),
        );
    }
    fn back(self, mail: Mailbox) {
        if self.from_watched.get_untracked() && self.lookup.with_untracked(Option::is_some) {
            self.show_watched(mail);
        } else {
            self.close();
        }
    }
    pub(super) fn view(self, mail: Mailbox) -> AnyView {
        let refresh = RenderEffect::new(move |previous: Option<(bool, u64)>| {
            let now = (self.open.get(), mail.folder.sync_revision.get());
            if now.0 && previous.is_some_and(|p| p.0 && p.1 != now.1) {
                self.refresh(mail);
            }
            now
        });
        on_cleanup_local(move || drop(refresh));
        AnyView::new(view! {
            for _conversation in move || self.open.get().then_some(()), key=|_: &()| () {
                {{self.page(mail)}}
            }
        })
    }

    fn page(self, mail: Mailbox) -> AnyView {
        let preview = Preview::new(mail);
        AnyView::new(view! {
            ContentPage {
                PageHeader {
                    IconButton(icon=IconName::ArrowLeft,label=text("mail-conversation-back"),on:click=move |_|self.back(mail))
                    PageTitle {{move || self.detail.with(|thread| match thread {
                        Some(thread) => rows::subject(&thread.summary.subject),
                        None if self.lookup.with(Option::is_some) => text("mail-conversation"),
                        None => text("mail-watched-entry"),
                    })}}
                    PageActions {
                        {move || self.detail.get().map(|thread|self.actions(mail,thread,preview))}
                    }
                }
                {move || self.busy.get().then(||view! {PageNotice(a11y:role=Role::Status) {{text("mail-conversation-loading")}}}.into_view())}
                {move || (!self.notice.get().is_empty()).then(||view!{PageNotice(a11y:role=Role::Alert) {{move||self.notice.get()}}}.into_view())}
                PageTableArea { MailList {
                    {move || self.detail.get().map(|thread|self.detail_view(mail,thread))}
                    {move || self.lookup.with(Option::is_none).then(||self.watched_view(mail))}
                }}
                {preview.view()}
            }
        })
    }
}
