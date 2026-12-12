use super::{Mailbox, Message, excerpt, subject, text};
use crate::entities::inbox::labels::Tag;
use gds::ui::{
    IconName, IconProps, list::ListRowProps, menu::ContextMenuHostProps, time::Timestamp,
};
use std::{rc::Rc, time::SystemTime};
use zgui::{prelude::*, reactive::Memo};

#[derive(Clone, Default, PartialEq)]
struct Summary {
    title: String,
    sender: String,
    accessible: String,
    tags: Vec<Tag>,
    sent: Option<SystemTime>,
    description: String,
    starred: bool,
    unread: bool,
    has_files: bool,
    headers_only: bool,
}

impl Summary {
    fn from_message(message: &Message, table: bool) -> Self {
        let title = subject(message);
        let sender = if message.sender_label.is_empty() {
            text("mail-unknown-sender")
        } else {
            message.sender_label.clone()
        };
        let has_files = message.attachments.iter().any(|a| !a.inline);
        let remote = message.remote_id.map(|(_, uid)| uid);
        let unread = remote.is_some()
            && !message
                .flags
                .iter()
                .any(|f| f.eq_ignore_ascii_case(r"\Seen"));
        let starred = message
            .flags
            .iter()
            .any(|f| f.eq_ignore_ascii_case(r"\Flagged"));
        let headers_only = !message.body_cached && remote.is_some();
        let accessible = [
            Some(message.from.clone())
                .filter(|s| !s.is_empty())
                .or_else(|| Some(sender.clone())),
            Some(title.clone()),
            unread.then(|| text("mail-org-unread-label")),
            has_files.then(|| text("mail-attached-file")),
            starred.then(|| text("mail-org-starred-label")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        Self {
            title,
            sender,
            accessible,
            starred,
            unread,
            has_files,
            headers_only,
            tags: message.labels.clone(),
            sent: message.sent_at,
            description: if table {
                String::new()
            } else {
                excerpt(&message.text)
            },
        }
    }

    fn fields(self, mail: Mailbox, table: bool) -> AnyView {
        let Self {
            title,
            sender,
            tags,
            sent,
            description,
            starred,
            has_files,
            headers_only,
            ..
        } = self;
        let tags = super::super::organize::chips(&tags, false);
        let sent = Timestamp::new(sent).into_view();
        let topic = view! {
            column(class="mail-row-topic", style:flex=move || mail.workspace.flex(true)) {
                row(class="mail-list-subject-line") {
                    text(class="mail-list-subject") {{title}}
                    {starred.then(|| view! {
                        Icon(name=IconName::Star, class="mail-org-indicator", size=12., label=text("mail-org-starred-label"))
                    }.into_view())}
                    {has_files.then(|| view! {
                        Icon(name=IconName::Paperclip, size=12., label=text("mail-attached-file"))
                    }.into_view())}
                    {headers_only.then(|| view! {
                        Icon(name=IconName::Download, class="mail-row-cloud-icon", size=12., label=text("mail-search-header-only"))
                    }.into_view())}
                }
                {tags}
            }
        };
        if table {
            AnyView::new(view! {row(class="mail-row-fields mail-inbox-fields") {
                {topic}
                text(class="mail-list-from", style:flex=move || mail.workspace.flex(false)) {{sender}}
                box(class="mail-row-date", style:width=move || mail.workspace.date_width()) {{sent}}
            }})
        } else {
            AnyView::new(
                view! {column(class="mail-row-fields mail-inbox-fields mail-preview-fields") {
                    row(class="mail-preview-byline") {
                        text(class="mail-list-from") {{sender}}
                        box(class="mail-row-date") {{sent}}
                    }
                    {topic}
                    {(!description.is_empty()).then(|| view! {text(class="mail-list-excerpt"){{description}}})}
                }},
            )
        }
    }
}

impl Mailbox {
    pub(super) fn entry(self, index: usize, remote: Option<u32>, table: bool) -> AnyView {
        let row_ref = self.listing.row_ref(index);
        let summary = Memo::new(move |_| {
            self.reader.messages.with(|ms| {
                ms.get(index)
                    .map(|m| Summary::from_message(m, table))
                    .unwrap_or_default()
            })
        });
        let picked = Signal::derive_local(move || {
            if self.organize.in_selection() {
                remote.is_some_and(|uid| self.organize.picked(uid))
            } else {
                self.reader.selected.get() == index
            }
        });
        let context_model = Rc::new(move || {
            let snap = summary.get_untracked();
            self.organize
                .row_context_model(self, index, snap.unread, snap.starred, remote)
        });
        AnyView::new(view! {
            ContextMenuHost(model = context_model) {
                ListRow(
                    node_ref = row_ref,
                    index = index,
                    selected = picked,
                    class = "mail-list-row mail-inbox-row",
                    class:mail-org-unread = move || summary.with(|s| s.unread),
                    attr:tabindex = move || Some(if self.reader.selected.get() == index { "0" } else { "-1" }.to_owned()),
                    a11y:role = zgui::vocab::Role::ListBoxOption,
                    a11y:label = move || summary.with(|s| s.accessible.clone()),
                    on:focus_in = move |_| self.listing.row_focused(index),
                    on:click = move |ev: &mut EventCx<'_, events::Click>| self.organize.click(self, index, ev.modifiers),
                    on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                        if self.keys.composing.get_untracked() {
                            return;
                        }
                        if remote.is_some()
                            && ev.modifiers.held() == Modifiers::CONTROL
                            && ev.key.as_str().is_some_and(|k| k.eq_ignore_ascii_case("a"))
                        {
                            ev.prevent_default();
                            ev.stop_propagation();
                            self.organize.select_page(self);
                        } else if !(ev.modifiers.alt() || ev.modifiers.meta())
                            && (ev.key == Key::Named(NamedKey::Enter) || ev.key.as_str() == Some(" "))
                        {
                            ev.prevent_default();
                            ev.stop_propagation();
                            self.keys.open_row(self, index, ev.modifiers);
                        }
                    },
                ) {
                    box(class = "mail-row-state") {
                        {move || if self.organize.in_selection() {
                            let checked = remote.is_some_and(|uid| self.organize.picked(uid));
                            AnyView::new(view! {
                                box(
                                    class = "mail-row-checkbox",
                                    attr:data-checked = checked.then(|| "true".to_owned()),
                                    a11y:hidden = true,
                                ) {
                                    {checked.then(|| view! { Icon(name = IconName::Check, size = 12.) }.into_view())}
                                }
                            })
                        } else {
                            AnyView::new(view! {
                                {move || summary.with(|s| s.unread).then(|| view! {
                                    box(class = "mail-unread-dot", a11y:hidden = true) {}
                                })}
                            })
                        }}
                    }
                    {move || summary.get().fields(self, table)}
                }
            }
        })
    }
}
