use super::*;
use crate::entities::inbox::conversation::Row;
use gds::ui::{IconButtonProps, IconName};

fn counts(summary: &Summary) -> String {
    gds::t_untracked!(
        "mail-conversation-counts",
        count = summary.count as i64,
        unread = summary.unread as i64,
        fresh = summary.new as i64
    )
}

fn subject(value: &str) -> String {
    if value.trim().is_empty() {
        text("mail-no-subject")
    } else {
        value.to_owned()
    }
}

impl Conversations {
    pub(super) fn detail_view(self, mail: Mailbox, thread: Rc<Thread>) -> AnyView {
        let summary = &thread.summary;
        let heading = subject(&summary.subject);
        let totals = counts(summary);
        let muted = summary.muted;
        let watched = summary.watched;
        AnyView::new(view! {
            column(class="mail-thread-content") {
                text(class="mail-thread-title") {{heading}}
                text(class="mail-thread-meta") {{totals}}
                row(class="mail-thread-tools") {
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,
                        disabled=Signal::derive_local(move || self.busy.get()),
                        on:click=move |_|self.option(mail,OptionKind::Watched,!watched)) {
                        {text(if watched {"mail-thread-unwatch"} else {"mail-thread-watch"})}
                    }
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,
                        disabled=Signal::derive_local(move || self.busy.get()),
                        on:click=move |_|self.option(mail,OptionKind::Muted,!muted)) {
                        {text(if muted {"mail-thread-unmute"} else {"mail-thread-mute"})}
                    }
                }
                {move || {
                    let collapsed = self.collapsed.get();
                    let mut hidden = None;
                    let mut rows=thread.rows.iter().filter_map(|row| {
                        if hidden.is_some_and(|depth| row.depth > depth) { return None; }
                        let folded = collapsed.contains(&row.token);
                        hidden = folded.then_some(row.depth);
                        Some((row,folded))
                    });
                    let mut visible:Vec<_>=rows.by_ref().take(self.visible_rows.get()).map(|(row,folded)|self.message_row(mail,row,folded)).collect();
                    if rows.next().is_some() {
                        visible.push(AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,
                            on:click=move |_| self.visible_rows.update(|n|*n+=50)) {{text("mail-thread-show-more")}}}));
                    }
                    visible
                }}
            }
        })
    }

    fn message_row(self, mail: Mailbox, row: &Row, folded: bool) -> AnyView {
        let indent = format!("{}px", row.depth.min(6) * 12);
        let heading = subject(&row.subject);
        let sender = if row.sender.trim().is_empty() {
            text("mail-unknown-sender")
        } else {
            row.sender.clone()
        };
        let token = row.token.clone();
        let disclosure = row.children.then(|| {
            AnyView::new(view! {
                IconButton(size=ButtonSize::IconSm,
                    icon=if folded {IconName::ChevronRight} else {IconName::ChevronDown},
                    label=text(if folded {"mail-thread-expand"} else {"mail-thread-collapse"}),
                    on:click=move |_| self.collapsed.update(|nodes| {
                        if !nodes.remove(&token) {nodes.insert(token.clone());}
                    }))
            })
        });
        let links = row
            .copies
            .iter()
            .cloned()
            .map(|at| {
                let folder = at.folder.clone();
                AnyView::new(
                    view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,
                    on:click=move |_| {
                        let account = self.account.get_untracked();
                        self.close();
                        mail.locate_message(account,at.folder.clone(),at.epoch,at.uid);
                    }) {{folder}}},
                )
            })
            .collect::<Vec<_>>();
        AnyView::new(view! {
            column(class="mail-thread-row",style:padding-left=indent) {
                row(class="mail-thread-byline") {
                    {disclosure}
                    text(class="mail-thread-sender") {{sender}}
                    {row.unread.then(||view!{text(class="mail-thread-marker") {{text("mail-search-unread")}}})}
                    {row.new.then(||view!{text(class="mail-thread-marker") {{text("mail-thread-new")}}})}
                }
                text(class="mail-thread-subject") {{heading}}
                {row.missing_parent.then(|| view!{text(class="mail-thread-meta") {{text("mail-thread-parent-missing")}}})}
                row(class="mail-thread-tools") {{links}}
            }
        })
    }

    pub(super) fn watched_view(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            column(class="mail-thread-content") {
                {move || (!self.busy.get() && self.notice.with(String::is_empty) && self.watched.with(Vec::is_empty))
                    .then(||view!{text(class="mail-thread-meta") {{text("mail-thread-none-watched")}}})}
                {move || self.watched.get().into_iter().map(|entry| {
                    let heading=subject(&entry.subject);
                    let totals=counts(&entry);
                    let muted=entry.muted;
                    view! {
                        column(class="mail-thread-row") {
                            Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,
                                   on:click=move |_|self.open_thread(mail,Lookup::Token(entry.anchor.clone()))) {{heading}}
                            text(class="mail-thread-meta") {{totals}}
                            {muted.then(||view!{text(class="mail-thread-meta") {{text("mail-thread-muted")}}})}
                        }
                    }
                }).collect::<Vec<_>>()}
            }
        })
    }
}
