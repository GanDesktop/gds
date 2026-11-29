//! Messages on the current cached page, with a local sender/subject filter.
mod sort;

use super::transport::PAGE_SIZE;
use super::{Mailbox, subject};
use crate::entities::{inbox::listing::Column, message::Message};
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::InputFieldProps,
        list::ListRowProps,
        page::{PageHeaderProps, PageTableAreaProps, PageTitleProps},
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

#[derive(Clone, Copy)]
pub(super) enum Neighbor {
    Row(usize),
    Page(bool),
}

impl Mailbox {
    pub(super) fn matching_indices(self, messages: &[Message], query: &str) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        let mut rows: Vec<_> = messages
            .iter()
            .enumerate()
            .filter(|(_, m)| matches(m, &query))
            .map(|(i, _)| i)
            .collect();
        if !rows.is_empty() && messages[rows[0]].remote_id.is_none() {
            let order = self.listing.order.get();
            match order.column {
                Column::Date => rows.sort_by_key(|&i| (messages[i].sent_at, i)),
                Column::Subject => {
                    rows.sort_by_cached_key(|&i| (messages[i].subject.trim().to_lowercase(), i))
                }
                Column::Sender => rows.sort_by_cached_key(|&i| {
                    (
                        messages[i].sender_label.to_lowercase(),
                        messages[i]
                            .sender_address
                            .as_deref()
                            .unwrap_or_default()
                            .to_lowercase(),
                        i,
                    )
                }),
            }
            if order.descending {
                rows.reverse();
            }
        }
        rows
    }

    pub(super) fn has_matches(self) -> bool {
        let query = self.filter.get().trim().to_lowercase();
        self.messages
            .with(|messages| messages.iter().any(|m| matches(m, &query)))
    }

    pub(super) fn reconcile_filter(self) -> bool {
        let messages = self.messages.get_untracked();
        let query = self.filter.get_untracked().trim().to_lowercase();
        let selected = self.selected.get_untracked();
        if messages.get(selected).is_some_and(|m| matches(m, &query)) {
            return true;
        }
        let Some(first) = messages.iter().position(|m| matches(m, &query)) else {
            return false;
        };
        self.select(first);
        true
    }

    pub(super) fn neighbor(self, next: bool) -> Signal<Option<Neighbor>, LocalStorage> {
        Signal::derive_local(move || self.adjacent(next))
    }

    pub(super) fn adjacent(self, next: bool) -> Option<Neighbor> {
        let filter = self.filter.get();
        let ids = self.matching_indices(&self.messages.get(), &filter);
        let selected = self.selected.get();
        let position = ids.iter().position(|&i| i == selected)?;
        let adjacent = if next {
            ids.get(position + 1)
        } else {
            position.checked_sub(1).and_then(|i| ids.get(i))
        };
        adjacent.copied().map(Neighbor::Row).or_else(|| {
            let range = self.listing.range.get();
            (filter.trim().is_empty()
                && !self.fetching.get()
                && if next {
                    range.start + PAGE_SIZE < range.total
                } else {
                    range.start > 0
                })
            .then_some(Neighbor::Page(next))
        })
    }

    pub(super) fn open_neighbor(self, target: Neighbor) {
        match target {
            Neighbor::Row(i) => {
                self.open_message(i);
                self.listing.reveal_row(i);
            }
            Neighbor::Page(next) => self.step_page(next, true),
        }
    }

    pub(super) fn open_message(self, index: usize) {
        if !self.single_pane.get_untracked() || !self.showing_reader.get_untracked() {
            self.listing.capture();
        }
        self.selection_intent.update(|version| *version += 1);
        if self.selected.get_untracked() != index || !self.showing_reader.get_untracked() {
            self.mode.set(self.workspace.layout.get_untracked().mode);
        }
        if self.selected.get_untracked() != index {
            self.select(index);
        }
        self.showing_reader.set(true);
        self.draft.visible.set(false);
        self.seen.opened(self, index);
        // Leave mixed messages at their attachment controls. Older headers and normal text,
        // HTML, alternate or related bodies retain automatic, cancellable reading.
        let mixed = self.messages.with_untracked(|ms| {
            ms.get(index).is_some_and(|m| {
                use mailparse::MailHeaderMap;
                mailparse::parse_headers(m.headers())
                    .ok()
                    .is_some_and(|(headers, _)| {
                        let mime = headers
                            .get_first_value("Content-Type")
                            .map(|v| mailparse::parse_content_type(&v).mimetype);
                        matches!(
                            mime.as_deref(),
                            Some("multipart/mixed" | "multipart/digest")
                        ) || headers
                            .get_first_value("Content-Disposition")
                            .is_some_and(|v| v.to_ascii_lowercase().starts_with("attachment"))
                    })
            })
        });
        if !mixed {
            self.download_selected();
        }
    }

    fn entry(self, index: usize, message: &Message, table: bool) -> AnyView {
        let row_ref = self.listing.row_ref(index);
        let tags = super::organize::chips(&message.labels, false);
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
        let accessible = [
            Some(message.from.clone())
                .filter(|s| !s.is_empty())
                .or_else(|| Some(sender.clone())),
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
        let topic = view! {
            column(class="mail-row-topic", style:flex=move || self.workspace.flex(true)) {
                row(class="mail-list-subject-line") {
                    text(class="mail-list-subject") {{title}}
                    {starred.then(||view!{Icon(name=IconName::Star,class="mail-org-indicator",size=12.,label=text("mail-org-starred-label"))}.into_view())}
                    {has_files.then(||view!{Icon(name=IconName::Files,size=12.,label=text("mail-attached-file"))}.into_view())}
                }
                {tags}
            }
        };
        let fields = if table {
            AnyView::new(view! {row(class="mail-row-fields mail-inbox-fields") {
                {topic}
                text(class="mail-list-from",style:flex=move || self.workspace.flex(false)) {{sender}}
                box(class="mail-row-date",style:width=move || self.workspace.date_width()) {{sent}}
            }})
        } else {
            let description = excerpt(&message.text);
            AnyView::new(
                view! {column(class="mail-row-fields mail-inbox-fields mail-preview-fields") {
                    row(class="mail-preview-byline") {
                        text(class="mail-list-from") {{sender}}
                        box(class="mail-row-date") {{sent}}
                    }
                    {topic}
                    {(!description.is_empty()).then(||view!{text(class="mail-list-excerpt"){{description}}})}
                }},
            )
        };
        AnyView::new(view! {
            ListRow(node_ref=row_ref, index=index, selected=picked, class = "mail-list-row mail-inbox-row", class:mail-org-unread = unread,
                attr:tabindex = move || Some(if self.selected.get()==index {"0"} else {"-1"}.to_owned()), a11y:role = zgui::vocab::Role::ListBoxOption,
                a11y:label = accessible,
                on:click = move |ev: &mut EventCx<'_, events::Click>| self.organize.click(self,index,ev.modifiers),
                on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                    if self.keys.composing.get_untracked(){return;}
                    if remote.is_some() && ev.modifiers.held()==Modifiers::CONTROL && ev.key.as_str().is_some_and(|k|k.eq_ignore_ascii_case("a")) {
                        ev.prevent_default();ev.stop_propagation();self.organize.select_page(self);
                    }else if !(ev.modifiers.alt() || ev.modifiers.meta()) && (ev.key == Key::Named(NamedKey::Enter) || ev.key.as_str() == Some(" ")) {
                        ev.prevent_default(); ev.stop_propagation(); self.keys.open_row(self,index,ev.modifiers);
                    }
                }) {
                box(class = "mail-row-state") {
                    {unread.then(||view!{box(class="mail-unread-dot",a11y:hidden=true){}})}
                }
                {fields}
            }
        })
    }

    pub(super) fn folder_header(self, local: bool) -> AnyView {
        let filtering = RwSignal::new(false);
        let account_search = !local && self.account.with_value(|a| a.has_incoming());
        let input = NodeRef::new();
        let header = NodeRef::new();
        let bounds = header.observe_border_size();
        let compact =
            Signal::derive_local(move || bounds.get().is_some_and(|size| size.width.0 < 310.));
        let toggle_filter = move || {
            filtering.update(|show| *show = !*show);
            if filtering.get_untracked() {
                input.focus();
            } else {
                self.filter.set(String::new());
                self.organize.constrain(self.organize.visible(self));
            }
        };
        let binding = Binding::controlled(
            Signal::derive_local(move || self.filter.get()),
            move |value| {
                self.filter.set(value);
                self.reconcile_filter();
                self.organize.constrain(self.organize.visible(self));
            },
        );
        AnyView::new(view! {
            column(node_ref=header,class = "mail-folder-header",class:mail-inbox-tight=move||compact.get()) {
                PageHeader(class = "mail-folder-heading") {
                    PageTitle {{move || self.folder_name(local)}}
                    {move || {
                        let filtered = self.filter.with(|f| !f.trim().is_empty());
                        let range = self.listing.range.get();
                        let count = if local || filtered {
                            Some(self.matching_indices(&self.messages.get(), &self.filter.get()).len())
                        } else {
                            range.remote_before.is_none().then_some(range.total)
                        };
                        count.map(|count| view! { text(class="mail-folder-total") {{gds::t!("mail-visible-count",count=count as i64)}} })
                    }}
                    box(class = "mail-list-spacer") {}
                    {self.sort_menu(local, account_search, compact, filtering, toggle_filter)}
                    {account_search.then(||self.organize.tools(self))}
                    {account_search.then(|| view! {
                        IconButton(class="mail-filter-trigger", icon = IconName::ListFilter, label = text("mail-filter"),
                            toggled = Signal::derive_local(move || filtering.get()), on:click=move |_|toggle_filter())
                    }.into_view())}
                }
                box(class = "mail-list-filter-slot", class:mail-hidden = move || !filtering.get()) {
                    InputField(node_ref = input, class = "mail-list-filter", compact = true, value = binding, clearable = true,
                        leading_icon = IconName::ListFilter, label = text("mail-filter"), placeholder = text("mail-filter"))
                }
            }
        })
    }

    fn sort_column(self, column: Column, label: &'static str, local: bool) -> AnyView {
        AnyView::new(view! {
            Button(size=ButtonSize::Sm, variant=ButtonVariant::Ghost,
                on:click=move |_| self.change_order(column,local)) {
                {text(label)}
                {move || {
                    let order = self.listing.order.get();
                    (order.column == column).then(|| {
                        let (icon, direction) = if order.descending {
                            (IconName::ChevronDown, "mail-list-descending")
                        } else {
                            (IconName::ChevronUp, "mail-list-ascending")
                        };
                        view! {Icon(name=icon, size=12., label=text(direction))}.into_view()
                    })
                }}
            }
        })
    }

    pub(super) fn list(self, local: bool, table: bool) -> AnyView {
        self.listing.observe_viewport();
        AnyView::new(view! {
            PageTableArea(class = "mail-list-pane mail-inbox-table-area", a11y:label=move||self.folder_name(local)) {
                row(class = "mail-column-head") {
                    row(class="mail-sort-names") {
                        box(class="mail-sort-subject",style:flex=move||self.workspace.flex(true)) {{self.sort_column(Column::Subject,"mail-subject",local)}}
                        box(class="mail-sort-sender",style:flex=move||self.workspace.flex(false)) {{self.sort_column(Column::Sender,"mail-from",local)}}
                    }
                    box(class="mail-sort-date",style:width=move||self.workspace.date_width()) {{self.sort_column(Column::Date,"mail-column-date",local)}}
                }
                scroll(class = "mail-list-scroll",node_ref=self.listing.viewport) {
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
                                indices.into_iter().map(|i| self.entry(i, &messages[i], table)).collect()
                            }
                        }}
                    }
                }
                {move || {
                    let r=self.listing.range.get();
                    (r.total>PAGE_SIZE || r.remote_before.is_some()).then(|| view! {
                        row(class = "mail-pagination") {
                            text(class="mail-page-range") {{gds::t!("mail-list-range",first=(r.start+1) as i64,last=(r.start+PAGE_SIZE).min(r.total) as i64)}}
                            {r.remote_before.map(|before|view! {
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.offline.get() || self.fetching.get()),
                                    on:click=move |_|self.sync.request(self,Some(before))) {{text("mail-list-remote-history")}}
                            }.into_view())}
                            box(class="mail-list-spacer") {}
                            IconButton(icon=IconName::ArrowLeft,label=text("mail-list-previous-page"),disabled=Signal::derive_local(move||self.fetching.get() || r.start==0),on:click=move |_|self.step_page(false,false))
                            IconButton(icon=IconName::ArrowRight,label=text("mail-list-next-page"),disabled=Signal::derive_local(move||self.fetching.get() || r.start+PAGE_SIZE>=r.total),on:click=move |_|self.step_page(true,false))
                        }
                    })
                }}
            }
        })
    }
}
