//! Messages on the current cached page, with a local sender/subject filter.
use super::{Mailbox, subject};
use crate::entities::message::Message;
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::InputFieldProps,
        page::{PageHeaderProps, PageTitleProps},
        time::Timestamp,
    },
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
            .map(|date| Timestamp::new(Some(date)).into_view())
            .unwrap_or_else(|| AnyView::new(view! { text { "—" } }));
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
                box(class = "mail-row-state") {
                    {unread.then(||view!{box(class="mail-unread-dot",a11y:hidden=true){}})}
                }
                column(class = "mail-row-fields") {
                    column(class = "mail-row-topic") {
                        row(class = "mail-list-subject-line") {
                            text(class = "mail-list-subject") {{title}}
                            {starred.then(||view!{Icon(name=IconName::Star,class="mail-org-indicator",size=12.,label=text("mail-org-starred-label"))}.into_view())}
                            {has_files.then(|| view! { Icon(name = IconName::Files, size = 12., label = text("mail-attached-file")) }.into_view())}
                        }
                        {preview}
                    }
                    text(class = "mail-list-from") {{sender}}
                }
                box(class = "mail-row-date") {{sent}}
            }
        })
    }

    pub(super) fn folder_header(
        self,
        local: bool,
        split: RwSignal<bool>,
        can_split: Signal<bool, LocalStorage>,
    ) -> AnyView {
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
            column(class = "mail-folder-header") {
                PageHeader(class = "mail-folder-heading") {
                    PageTitle {{move || self.folder_name(local)}}
                    text(class = "mail-folder-total") {{move || gds::t!("mail-visible-count", count = self.matching_indices(&self.messages.get(), &self.filter.get()).len() as i64)}}
                    box(class = "mail-list-spacer") {}
                    {account_search.then(||self.organize.tools(self))}
                    {account_search.then(|| view! {
                        IconButton(icon = IconName::ListFilter, label = text("mail-filter"),
                            toggled = Signal::derive_local(move || filtering.get()),
                            on:click = move |_| {
                                filtering.update(|show| *show = !*show);
                                if filtering.get_untracked() { input.focus(); } else {
                                    self.filter.set(String::new());
                                    self.organize.constrain(self.organize.visible(self));
                                }
                            })
                    }.into_view())}
                    {move || can_split.get().then(|| view! {
                        IconButton(icon = IconName::PanelRight, label = text("mail-split-reader"),
                            toggled = Signal::derive_local(move || split.get()),
                            on:click = move |_| {
                                split.update(|value| *value = !*value);
                                if !split.get_untracked() { self.showing_reader.set(false); }
                            })
                    }.into_view())}
                }
                box(class = "mail-list-filter-slot", class:mail-hidden = move || !filtering.get()) {
                    InputField(node_ref = input, class = "mail-list-filter", compact = true, value = binding, clearable = true,
                        leading_icon = IconName::ListFilter, label = text("mail-filter"), placeholder = text("mail-filter"))
                }
            }
        })
    }

    pub(super) fn list(self, local: bool) -> AnyView {
        AnyView::new(view! {
            column(class = "mail-list-pane", a11y:label=move||self.folder_name(local)) {
                row(class = "mail-column-head", a11y:hidden = true) {
                    box(class = "mail-row-state") {}
                    row(class = "mail-column-names") {
                        text(class = "mail-column-subject") {{text("mail-subject")}}
                        text(class = "mail-column-from") {{text("mail-from")}}
                    }
                    text(class = "mail-row-date") {{text("mail-column-date")}}
                }
                scroll(class = "mail-list-scroll") {
                    column(class = "mail-list-items", a11y:role=zgui::vocab::Role::ListBox, a11y:label=move||self.folder_name(local)) {
                        {move || {
                            let messages = self.messages.get();
                            let indices = self.matching_indices(&messages, &self.filter.get());
                            if indices.is_empty() {
                                let filtered = self.filter.with(|f| !f.trim().is_empty());
                                let label = if filtered { "mail-no-match" } else if self.fetching.get() { "mail-receiving" } else { "mail-empty" };
                                vec![AnyView::new(view! { column(class = "mail-list-empty") {
                                    text(a11y:role=zgui::vocab::Role::Status) {{text(label)}}
                                    {filtered.then(|| view! { Button(size=ButtonSize::Sm, variant=ButtonVariant::Outline, on:click=move |_| {
                                        self.filter.set(String::new());
                                        self.reconcile_filter();
                                    }) {{text("mail-clear-page-filter")}} }.into_view())}
                                } })]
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
