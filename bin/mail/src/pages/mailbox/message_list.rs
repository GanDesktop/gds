//! Messages on the current cached page, with a local sender/subject filter.
mod row;
mod sort;

use super::transport::PAGE_SIZE;
use super::{Mailbox, subject};
use crate::entities::{inbox::listing::Column, message::Message};
use crate::widgets::collection::{self, MailListProps};
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::InputFieldProps,
        page::{PageActionsProps, PageHeaderProps, PageTableAreaProps, PageTitleProps},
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
        let query = self.folder.filter.get().trim().to_lowercase();
        self.reader
            .messages
            .with(|messages| messages.iter().any(|m| matches(m, &query)))
    }

    pub(super) fn reconcile_filter(self) -> bool {
        let messages = self.reader.messages.get_untracked();
        let query = self.folder.filter.get_untracked().trim().to_lowercase();
        let selected = self.reader.selected.get_untracked();
        if messages.get(selected).is_some_and(|m| matches(m, &query)) {
            return true;
        }
        let Some(first) = messages.iter().position(|m| matches(m, &query)) else {
            return false;
        };
        self.select(first);
        true
    }

    pub(super) fn adjacent(self, next: bool) -> Option<Neighbor> {
        let filter = self.folder.filter.get();
        let ids = self.matching_indices(&self.reader.messages.get(), &filter);
        let selected = self.reader.selected.get();
        let position = ids.iter().position(|&i| i == selected)?;
        let adjacent = if next {
            ids.get(position + 1)
        } else {
            position.checked_sub(1).and_then(|i| ids.get(i))
        };
        adjacent.copied().map(Neighbor::Row).or_else(|| {
            let range = self.listing.range.get();
            (filter.trim().is_empty()
                && !self.folder.fetching.get()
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
        if !self.single_pane.get_untracked() || !self.reader.showing_reader.get_untracked() {
            self.listing.capture();
        }
        self.folder.selection_intent.update(|version| *version += 1);
        if self.reader.selected.get_untracked() != index
            || !self.reader.showing_reader.get_untracked()
        {
            self.reader
                .mode
                .set(self.workspace.layout.get_untracked().mode);
        }
        if self.reader.selected.get_untracked() != index {
            self.select(index);
        }
        self.reader.showing_reader.set(true);
        self.draft.visible.set(false);
        self.seen.opened(self, index);
        // Leave mixed messages at their attachment controls. Older headers and normal text,
        // HTML, alternate or related bodies retain automatic, cancellable reading.
        let mixed = self.reader.messages.with_untracked(|ms| {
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
                self.folder.filter.set(String::new());
                self.organize.constrain(self.organize.visible(self));
            }
        };
        let binding = Binding::controlled(
            Signal::derive_local(move || self.folder.filter.get()),
            move |value| {
                self.folder.filter.set(value);
                self.reconcile_filter();
                self.organize.constrain(self.organize.visible(self));
            },
        );
        let selecting =
            Signal::derive_local(move || account_search && self.organize.in_selection());
        let no_selection = Signal::derive_local(move || self.organize.selected_count() == 0);
        AnyView::new(view! {
            column(
                node_ref = header,
                class = "mail-folder-header",
                class:mail-inbox-tight = move || compact.get(),
                class:mail-inbox-selecting = move || selecting.get(),
            ) {
                {move || if selecting.get() {
                    AnyView::new(view! {
                        column(class = "mail-inbox-selection-header") {
                            row(class = "mail-inbox-batch-head") {
                                Button(
                                    class = "mail-batch-select-toggle",
                                    size = ButtonSize::Sm,
                                    variant = ButtonVariant::Ghost,
                                    tooltip = text("mail-org-select-all"),
                                    on:click = move |_| self.organize.toggle_page(self),
                                ) {
                                    box(
                                        class = "mail-row-checkbox mail-batch-checkbox",
                                        attr:data-checked = move || self.organize.all_visible_selected(self).then(|| "true".to_owned()),
                                        a11y:hidden = true,
                                    ) {
                                        {move || self.organize.all_visible_selected(self).then(|| view! {
                                            Icon(name = IconName::Check, size = 12.)
                                        }.into_view())}
                                    }
                                    text(class = "mail-batch-count") {{move || {
                                        let count = self.organize.selected_count();
                                        if count == 0 {
                                            text("mail-org-select")
                                        } else {
                                            gds::t!("mail-batch-selected", count = count as i64)
                                        }
                                    }}}
                                }
                                box(class = "mail-list-spacer") {}
                                Button(
                                    size = ButtonSize::Sm,
                                    variant = ButtonVariant::Ghost,
                                    on:click = move |_| self.organize.reset(),
                                ) {{text("mail-batch-done")}}
                            }
                            row(class = "mail-inbox-batch-actions") {
                                IconButton(
                                    icon = IconName::Eye,
                                    size = ButtonSize::IconSm,
                                    label = text("mail-batch-mark-read"),
                                    disabled = no_selection,
                                    on:click = move |_| self.organize.quick_seen(self, false, true),
                                )
                                IconButton(
                                    icon = IconName::Star,
                                    size = ButtonSize::IconSm,
                                    label = text("mail-batch-star"),
                                    disabled = no_selection,
                                    on:click = move |_| self.organize.quick_star(self, false, true),
                                )
                                IconButton(
                                    icon = IconName::Tag,
                                    size = ButtonSize::IconSm,
                                    label = text("mail-batch-labels"),
                                    disabled = no_selection,
                                    on:click = move |_| self.organize.quick_labels(self, false),
                                )
                                IconButton(
                                    icon = IconName::FolderInput,
                                    size = ButtonSize::IconSm,
                                    label = text("mail-batch-move"),
                                    disabled = no_selection,
                                    on:click = move |_| self.organize.quick_move(self, false),
                                )
                                IconButton(
                                    icon = IconName::Archive,
                                    size = ButtonSize::IconSm,
                                    label = text("mail-org-archive"),
                                    disabled = no_selection,
                                    on:click = move |_| self.organize.quick_archive(self, false),
                                )
                                IconButton(
                                    icon = IconName::Trash,
                                    size = ButtonSize::IconSm,
                                    label = text("mail-org-trash"),
                                    disabled = no_selection,
                                    on:click = move |_| self.organize.quick_trash(self, false),
                                )
                                box(class = "mail-list-spacer") {}
                                box { {self.organize.menu(self, false)} }
                            }
                        }
                    })
                } else {
                    AnyView::new(view! {
                        column(class = "mail-inbox-normal-header") {
                            PageHeader(class = "mail-folder-heading") {
                                PageTitle {{move || self.folder_name(local)}}
                                {move || {
                                    let filtered = self.folder.filter.with(|f| !f.trim().is_empty());
                                    let range = self.listing.range.get();
                                    let count = if local || filtered {
                                        Some(self.matching_indices(&self.reader.messages.get(), &self.folder.filter.get()).len())
                                    } else {
                                        range.remote_before.is_none().then_some(range.total)
                                    };
                                    count.map(|count| view! { text(class="mail-folder-total") {{gds::t!("mail-visible-count",count=count as i64)}} })
                                }}
                                PageActions(class="mail-folder-actions") {
                                    {self.sort_menu(local, account_search, compact, filtering, toggle_filter)}
                                    {account_search.then(||self.organize.tools(self))}
                                    {account_search.then(|| view! {
                                        IconButton(class="mail-filter-trigger", size=ButtonSize::IconSm, icon = IconName::ListFilter, label = text("mail-filter"),
                                            toggled = Signal::derive_local(move || filtering.get()), on:click=move |_|toggle_filter())
                                    }.into_view())}
                                }
                            }
                            {(local || account_search).then(|| view! {
                                box(class = "mail-inbox-search-slot") {
                                    {self.search.bar(self, local)}
                                }
                            }.into_view())}
                        }
                    })
                }}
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
        let entries = zgui::reactive::Memo::new(move |_| {
            let messages = self.reader.messages.get();
            self.matching_indices(&messages, &self.folder.filter.get())
                .into_iter()
                .map(|index| (index, messages[index].remote_id))
                .collect::<Vec<_>>()
        });
        AnyView::new(view! {
            PageTableArea(class = "mail-list-pane mail-inbox-table-area", a11y:label=move||self.folder_name(local)) {
                row(class = "mail-column-head") {
                    row(class="mail-sort-names") {
                        box(class="mail-sort-subject",style:flex=move||self.workspace.flex(true)) {{self.sort_column(Column::Subject,"mail-subject",local)}}
                        box(class="mail-sort-sender",style:flex=move||self.workspace.flex(false)) {{self.sort_column(Column::Sender,"mail-from",local)}}
                    }
                    box(class="mail-sort-date",style:width=move||self.workspace.date_width()) {{self.sort_column(Column::Date,"mail-column-date",local)}}
                }
                MailList(viewport=self.listing.viewport, class="mail-inbox-items", a11y:role=zgui::vocab::Role::ListBox, a11y:label=move||self.folder_name(local)) {
                        for entry in move || entries.get(), key=|e:&(usize, Option<(u32,u32)>)| *e {
                            {self.entry(entry.0,entry.1.map(|(_,uid)|uid),table)}
                        }
                        {move || entries.with(Vec::is_empty).then(|| {
                            let filtered = self.folder.filter.with(|f| !f.trim().is_empty());
                            let label = if filtered { "mail-no-match" } else if self.folder.fetching.get() { "mail-receiving" } else { "mail-empty" };
                            let action = filtered.then(|| AnyView::new(view! { Button(size=ButtonSize::Sm, variant=ButtonVariant::Outline, on:click=move |_| {
                                    self.folder.filter.set(String::new());
                                    self.reconcile_filter();
                                }) {{text("mail-clear-page-filter")}} }));
                            collection::empty(if filtered { IconName::Search } else { IconName::FolderDown }, text(label), action)
                        })}
                }
                {move || {
                    let r=self.listing.range.get();
                    (r.total>PAGE_SIZE || r.remote_before.is_some()).then(|| view! {
                        row(class = "mail-pagination") {
                            text(class="mail-page-range") {{gds::t!("mail-list-range",first=(r.start+1) as i64,last=(r.start+PAGE_SIZE).min(r.total) as i64)}}
                            {r.remote_before.map(|before|view! {
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.offline.get() || self.folder.fetching.get()),
                                    on:click=move |_|self.sync.request(self,Some(before))) {{text("mail-list-remote-history")}}
                            }.into_view())}
                            box(class="mail-list-spacer") {}
                            IconButton(size=ButtonSize::IconSm, icon=IconName::ArrowLeft,label=text("mail-list-previous-page"),disabled=Signal::derive_local(move||self.folder.fetching.get() || r.start==0),on:click=move |_|self.step_page(false,false))
                            IconButton(size=ButtonSize::IconSm, icon=IconName::ArrowRight,label=text("mail-list-next-page"),disabled=Signal::derive_local(move||self.folder.fetching.get() || r.start+PAGE_SIZE>=r.total),on:click=move |_|self.step_page(true,false))
                        }
                    })
                }}
            }
        })
    }
}
