//! Messages on the current cached page, with a local sender/subject filter.
use super::{Mailbox, subject};
use crate::entities::message::Message;
use gds::{
    i18n::text_untracked as text,
    ui::{IconButtonProps, IconName, IconProps, field::InputFieldProps, time::Timestamp},
};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

fn matches(message: &Message, query: &str) -> bool {
    query.is_empty()
        || message.subject.to_lowercase().contains(query)
        || message.from.to_lowercase().contains(query)
}

fn excerpt(body: &str) -> String {
    let mut snippet = String::new();
    let mut space = false;
    for ch in body.trim_start().chars().take(120) {
        if ch.is_whitespace() {
            space = true;
        } else {
            if space {
                snippet.push(' ');
            }
            space = false;
            snippet.push(ch);
        }
    }
    snippet
}

impl Mailbox {
    pub(super) fn matching_indices(self, messages: &[Message], query: &str) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        messages
            .iter()
            .enumerate()
            .filter(|(_, m)| matches(m, &query))
            .map(|(i, _)| i)
            .collect()
    }

    pub(super) fn has_matches(self) -> bool {
        let query = self.filter.get().trim().to_lowercase();
        self.messages
            .with(|messages| messages.iter().any(|m| matches(m, &query)))
    }

    pub(super) fn reconcile_filter(self) {
        let messages = self.messages.get_untracked();
        let query = self.filter.get_untracked().trim().to_lowercase();
        let selected = self.selected.get_untracked();
        if !messages.get(selected).is_some_and(|m| matches(m, &query))
            && let Some(first) = messages.iter().position(|m| matches(m, &query))
        {
            self.select(first);
        }
    }

    pub(super) fn neighbor(self, next: bool) -> Signal<Option<usize>, LocalStorage> {
        Signal::derive_local(move || {
            let ids = self.matching_indices(&self.messages.get(), &self.filter.get());
            let selected = self.selected.get();
            let position = ids.iter().position(|&i| i == selected)?;
            let adjacent = if next {
                position.checked_add(1)?
            } else {
                position.checked_sub(1)?
            };
            ids.get(adjacent).copied()
        })
    }

    pub(super) fn open_message(self, index: usize) {
        self.selection_intent.update(|version| *version += 1);
        if self.selected.get_untracked() != index {
            self.select(index);
        }
        self.showing_reader.set(true);
        self.draft.visible.set(false);
        self.download_selected();
    }

    fn entry(self, index: usize, message: &Message) -> AnyView {
        let title = subject(message);
        let sender = if message.sender_label.is_empty() {
            text("mail-unknown-sender")
        } else {
            message.sender_label.clone()
        };
        let description = excerpt(&message.text);
        let monogram = sender
            .split_whitespace()
            .filter_map(|word| word.chars().next())
            .take(2)
            .collect::<String>()
            .to_uppercase();
        let has_files = message.attachments.iter().any(|a| !a.inline);
        let preview = (!description.is_empty())
            .then(|| view! { text(class = "mail-list-excerpt") {{description}} });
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
        let accessible = [
            Some(sender.clone()),
            Some(title.clone()),
            unread.then(|| text("mail-org-unread-label")),
            starred.then(|| text("mail-org-starred-label")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let picked = Signal::derive_local(move || {
            if self.organize.in_selection() {
                remote.is_some_and(|uid| self.organize.picked(uid))
            } else {
                self.selected.get() == index
            }
        });
        let sent = message
            .sent_at
            .map(|date| Timestamp::new(Some(date)).into_view());
        AnyView::new(view! {
            row(class = "mail-list-row", class:mail-picked = move || picked.get(), class:mail-org-unread = unread,
                tabindex = Focus::Sequential, a11y:role = zgui::vocab::Role::ListBoxOption,
                a11y:label = accessible, a11y:selected = move || picked.get(),
                on:click = move |ev: &mut EventCx<'_, events::Click>| self.organize.click(self,index,ev.modifiers),
                on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                    if remote.is_some() && ev.modifiers.control() && ev.key.as_str().is_some_and(|k|k.eq_ignore_ascii_case("a")) {
                        ev.prevent_default();self.organize.select_page(self);
                    }else if ev.key == Key::Named(NamedKey::Enter) || ev.key.as_str() == Some(" ") {
                        ev.prevent_default(); self.organize.click(self,index,ev.modifiers);
                    }
                }) {
                box(class = "mail-monogram") { text {{monogram}} }
                column(class = "mail-list-summary") {
                    row(class = "mail-list-byline") {
                        text(class = "mail-list-from") {{sender}}
                        {sent}
                    }
                    row(class = "mail-list-subject-line") {
                        {unread.then(||view!{Icon(name=IconName::Circle,class="mail-org-indicator",size=8.,a11y:label=text("mail-org-unread-label"))}.into_view())}
                        {starred.then(||view!{Icon(name=IconName::Star,class="mail-org-indicator",size=12.,a11y:label=text("mail-org-starred-label"))}.into_view())}
                        text(class = "mail-list-subject") {{title}}
                        {has_files.then(|| view! { Icon(name = IconName::Files, size = 13., a11y:label = text("mail-attached-file")) }.into_view())}
                    }
                    {preview}
                }
            }
        })
    }

    pub(super) fn list(self, local: bool) -> AnyView {
        let filtering = RwSignal::new(false);
        let account_search = !local && self.account.with_value(|a| a.has_incoming());
        let input = NodeRef::new();
        let binding = Binding::controlled(
            Signal::derive_local(move || self.filter.get()),
            move |value| {
                self.filter.set(value);
                self.reconcile_filter();
                self.organize.constrain(self.organize.visible(self));
            },
        );
        AnyView::new(view! {
            column(class = "mail-list-pane", a11y:label=move||self.folder_name(local)) {
                column(class = "mail-list-header") {
                    row(class = "mail-list-title-row") {
                        text(class = "mail-list-title") {{move || self.folder_name(local)}}
                        text(class = "mail-list-count") {{move || self.matching_indices(&self.messages.get(), &self.filter.get()).len().to_string()}}
                        box(class = "mail-list-spacer") {}
                        {account_search.then(||self.organize.tools(self))}
                        {account_search.then(|| view! {
                            IconButton(icon = IconName::ListFilter, label = text("mail-filter"),
                                toggled = Signal::derive_local(move || filtering.get()),
                                on:click = move |_| {
                                    filtering.update(|show| *show = !*show);
                                    if filtering.get_untracked() { input.focus(); } else { self.filter.set(String::new()); }
                                })
                        }.into_view())}
                    }
                    box(class = "mail-list-filter-slot", class:mail-hidden = move || !filtering.get()) {
                        InputField(node_ref = input, class = "mail-list-filter", compact = true, value = binding, clearable = true,
                            leading_icon = IconName::ListFilter, label = text("mail-filter"), placeholder = text("mail-filter"))
                    }
                }
                scroll(class = "mail-list-scroll") {
                    column(class = "mail-list-items", a11y:role=zgui::vocab::Role::ListBox, a11y:label=move||self.folder_name(local)) {
                        {move || {
                            let messages = self.messages.get();
                            let indices = self.matching_indices(&messages, &self.filter.get());
                            if indices.is_empty() {
                                let label = text(if self.filter.with(|f| f.trim().is_empty()) { "mail-empty" } else { "mail-no-match" });
                                vec![AnyView::new(view! { text(class = "mail-list-empty") {{label}} })]
                            } else {
                                indices.into_iter().map(|i| self.entry(i, &messages[i])).collect()
                            }
                        }}
                    }
                }
                {move || (self.history.with(|h| h.len() > 1) || self.next_before.get().is_some()).then(|| view! {
                    row(class = "mail-pagination") {
                        IconButton(icon = IconName::ArrowLeft, label = text("mail-newer"),
                            disabled = Signal::derive_local(move || self.fetching.get() || self.history.with(|h| h.len() <= 1)),
                            on:click = move |_| self.newer())
                        IconButton(icon = IconName::ArrowRight, label = text("mail-older"),
                            disabled = Signal::derive_local(move || self.fetching.get() || self.next_before.get().is_none()),
                            on:click = move |_| self.older())
                    }
                })}
            }
        })
    }
}
