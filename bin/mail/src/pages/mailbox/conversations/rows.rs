use super::*;
use crate::entities::inbox::conversation::Row;
use gds::ui::menu::{AnchoredMenuProps, MenuModel, render_entries};
use zgui::reactive::UnsyncCallback;
use zgui_ui_primitives::{Align, Placement, Side};

fn counts(summary: &Summary) -> String {
    gds::t_untracked!(
        "mail-conversation-counts",
        count = summary.count as i64,
        unread = summary.unread as i64,
        fresh = summary.new as i64
    )
}

pub(super) fn subject(value: &str) -> String {
    if value.trim().is_empty() {
        text("mail-no-subject")
    } else {
        value.to_owned()
    }
}

impl Conversations {
    pub(super) fn actions(self, mail: Mailbox, thread: Rc<Thread>, preview: Preview) -> AnyView {
        let open = RwSignal::new_local(false);
        let anchor = NodeRef::new();
        let watched = thread.summary.watched;
        let muted = thread.summary.muted;
        let entries = move || {
            let mut menu = MenuModel::new();
            for (key, selected, option) in [
                ("mail-thread-watch", watched, OptionKind::Watched),
                ("mail-thread-mute", muted, OptionKind::Muted),
            ] {
                menu.checkbox(
                    text(key),
                    selected,
                    self.busy.get(),
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        self.option(mail, option, !selected);
                    }),
                );
            }
            render_entries(menu.entries)
        };
        AnyView::new(view! {
            row(class="mail-thread-tools") {
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,
                    on:click=move |_|preview.print_thread(&thread)) {{text("mail-print-thread")}}
                box {
                    IconButton(node_ref=anchor, icon=IconName::Ellipsis, label=text("mail-thread-options"),
                        active=Signal::derive_local(move ||open.get()), a11y:has_popup=zgui::vocab::HasPopup::Menu,
                        a11y:expanded=move ||open.get(), on:click=move |_|open.update(|v|*v = !*v))
                    AnchoredMenu(anchor=anchor, open=open, placement=Placement::new(Side::Bottom,Align::End)) {{entries}}
                }
            }
        })
    }

    pub(super) fn detail_view(self, mail: Mailbox, thread: Rc<Thread>) -> AnyView {
        let totals = counts(&thread.summary);
        AnyView::new(view! {
            column(class="mail-thread-content") {
                text(class="mail-thread-counts") {{totals}}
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
        let indent = format!("{}px", 8 + row.depth.min(6) * 14);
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
        let active_folder = mail.active_folder.get_untracked();
        let preferred = row
            .copies
            .iter()
            .find(|loc| loc.folder == active_folder)
            .or_else(|| row.copies.first())
            .cloned();
        let locate = move |at: Location| {
            let account = self.account.get_untracked();
            self.close();
            mail.locate_message(account, at.folder, at.epoch, at.uid);
        };
        let links = row.copies.iter().cloned().map(|at| {
            let folder = if at.folder.eq_ignore_ascii_case("INBOX") { text("mail-folder") } else { at.folder.clone() };
            AnyView::new(view! {
                Button(class="mail-thread-copy",icon=IconName::Folder, size=ButtonSize::Sm,variant=ButtonVariant::Ghost,
                    on:click=move |_|locate(at.clone())) {{folder}}
            })
        }).collect::<Vec<_>>();
        AnyView::new(view! {
            row(class="mail-thread-row",style:padding-left=indent) {
                box(class="mail-thread-branch") {{disclosure}}
                column(class="mail-thread-message") {
                    row(class="mail-thread-byline") {
                        Button(class="mail-thread-open",size=ButtonSize::Sm,variant=ButtonVariant::Ghost,
                            disabled=preferred.is_none(),on:click=move |_|{if let Some(at)=preferred.clone(){locate(at)}}) {{heading}}
                        {row.unread.then(||view!{text(class="mail-thread-marker") {{text("mail-search-unread")}}})}
                        {row.new.then(||view!{text(class="mail-thread-marker") {{text("mail-thread-new")}}})}
                    }
                    text(class="mail-thread-sender") {{sender}}
                    {row.missing_parent.then(|| view!{text(class="mail-thread-meta") {{text("mail-thread-parent-missing")}}})}
                }
                row(class="mail-thread-folders") {{links}}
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
                        column(class="mail-thread-watched") {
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
