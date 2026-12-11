use super::{Mailbox, transport::PAGE_SIZE};
use crate::entities::inbox::listing::{Column, Order, Position, Range};
use std::collections::HashMap;
use zgui::{
    prelude::*,
    reactive::{RenderEffect, StoredValue, on_cleanup_local},
};

#[derive(Clone, Copy)]
pub(super) struct Bookmark {
    pub position: Position,
    pub order: Order,
    pub selected: usize,
    scroll: Option<ScrollTarget>,
}

#[derive(Clone, Copy)]
pub(super) enum AfterPage {
    Keep,
    OpenEdge(bool),
    FocusEdge(bool),
    Restore(Bookmark),
}

#[derive(Clone, Copy)]
pub(super) struct Navigation {
    pub order: RwSignal<Order>,
    pub range: RwSignal<Range>,
    pub viewport: NodeRef,
    saved: StoredValue<Option<ScrollTarget>, LocalStorage>,
    restore: RwSignal<Option<ScrollTarget>, LocalStorage>,
    reveal: RwSignal<Option<usize>>,
    focus: RwSignal<Option<usize>>,
    bookmarks: StoredValue<HashMap<String, Bookmark>, LocalStorage>,
}

impl Navigation {
    pub(super) fn new() -> Self {
        Self {
            order: RwSignal::new(Order::default()),
            range: RwSignal::new(Range::default()),
            viewport: NodeRef::new(),
            saved: StoredValue::new_local(None),
            restore: RwSignal::new_local(None),
            reveal: RwSignal::new(None),
            focus: RwSignal::new(None),
            bookmarks: StoredValue::new_local(HashMap::new()),
        }
    }

    pub(super) fn capture(self) {
        self.saved
            .set_value(Some(ScrollTarget::Offset(self.viewport.scroll_offset())));
    }

    pub(super) fn reset_scroll(self) {
        self.saved.set_value(None);
        self.focus.set(None);
        self.reveal.set(None);
        self.restore
            .set(Some(ScrollTarget::Offset(Default::default())));
    }

    pub(super) fn reveal_row(self, index: usize) {
        self.saved.set_value(None);
        self.restore.set(None);
        self.reveal.set(Some(index));
    }

    pub(super) fn observe_viewport(self) {
        let size = self.viewport.observe_border_size();
        let effect = RenderEffect::new(move |_| {
            if let Some(target) = self.restore.get()
                && size.get().is_some_and(|s| s.height.0 > 0.)
            {
                self.viewport.scroll_to(target, ScrollBehavior::Instant);
                self.restore.set(None);
            }
        });
        on_cleanup_local(move || drop(effect));
    }

    pub(super) fn focus_row(self, index: usize) {
        self.focus.set(Some(index));
    }

    pub(super) fn row_focused(self, index: usize) {
        if self.focus.get_untracked() == Some(index) {
            self.focus.set(None);
        }
    }

    pub(super) fn row_ref(self, index: usize) -> NodeRef {
        let row = NodeRef::new();
        let size = row.observe_border_size();
        let effect = RenderEffect::new(move |_| {
            if self.focus.get() == Some(index) && size.get().is_some_and(|s| s.height.0 > 0.) {
                if row
                    .get()
                    .is_some_and(|id| Some(id) == zgui::view::focused_node().get_untracked())
                {
                    self.row_focused(index);
                } else {
                    row.focus();
                }
                row.scroll_to(ScrollTarget::IntoView, ScrollBehavior::Instant);
            }
            if self.reveal.get() == Some(index) && size.get().is_some_and(|s| s.height.0 > 0.) {
                row.scroll_to(ScrollTarget::IntoView, ScrollBehavior::Instant);
                self.reveal.set(None);
            }
        });
        on_cleanup_local(move || drop(effect));
        row
    }
}

impl Mailbox {
    pub(super) fn remember_folder(self) {
        let position = self.current_position();
        if position.anchor.is_none() {
            return;
        }
        let list_is_visible = (!self.single_pane.get_untracked()
            || !self.reader.showing_reader.get_untracked())
            && !self.search.is_open_untracked()
            && !self.draft.visible.get_untracked();
        let scroll = if !self.folder.filter.with_untracked(|f| f.trim().is_empty()) {
            None
        } else if list_is_visible {
            Some(ScrollTarget::Offset(self.listing.viewport.scroll_offset()))
        } else {
            self.listing.saved.get_value()
        };
        let bookmark = Bookmark {
            position,
            order: self.listing.order.get_untracked(),
            selected: self.reader.selected.get_untracked(),
            scroll,
        };
        self.listing.bookmarks.update_value(|folders| {
            folders.insert(self.folder.active.get_untracked(), bookmark);
        });
    }

    pub(super) fn bookmark(self, folder: &str) -> Option<Bookmark> {
        self.listing
            .bookmarks
            .with_value(|saved| saved.get(folder).copied())
    }

    pub(super) fn restore_bookmark(self, bookmark: Bookmark) {
        let index = self.reader.messages.with_untracked(|messages| {
            messages
                .iter()
                .position(|message| message.remote_id == bookmark.position.anchor)
        });
        if let Some(index) = index {
            self.select(index);
            if let Some(target) = bookmark.scroll
                && index == bookmark.selected
            {
                self.listing.saved.set_value(Some(target));
                self.listing.reveal.set(None);
                self.listing.restore.set(Some(target));
            } else {
                self.listing.reveal_row(index);
            }
        }
    }

    pub(super) fn restore_list(self) {
        if let Some(point) = self.listing.saved.get_value() {
            self.listing.restore.set(Some(point));
        } else {
            self.listing
                .reveal_row(self.reader.selected.get_untracked());
        }
    }

    pub(super) fn current_position(self) -> Position {
        Position {
            start: self.listing.range.get_untracked().start,
            anchor: self.reader.messages.with_untracked(|m| {
                m.get(self.reader.selected.get_untracked())
                    .and_then(|m| m.remote_id)
            }),
            require_anchor: false,
        }
    }

    pub(super) fn change_order(self, column: Column, local: bool) {
        self.listing
            .order
            .update(|order| *order = order.choose(column));
        self.save_order();
        if local {
            self.listing
                .reveal_row(self.reader.selected.get_untracked());
        } else {
            self.read_position(self.current_position(), false, None, AfterPage::Keep);
        }
    }

    pub(super) fn focus_adjacent_page(self, next: bool) {
        self.turn_page(next, AfterPage::FocusEdge(next));
    }
    pub(super) fn step_page(self, next: bool, open_edge: bool) {
        self.turn_page(
            next,
            if open_edge {
                AfterPage::OpenEdge(next)
            } else {
                AfterPage::Keep
            },
        );
    }
    fn turn_page(self, next: bool, after: AfterPage) {
        let range = self.listing.range.get_untracked();
        if (next && range.start + PAGE_SIZE >= range.total) || (!next && range.start == 0) {
            return;
        }
        let start = if next {
            range.start + PAGE_SIZE
        } else {
            range.start.saturating_sub(PAGE_SIZE)
        };
        self.folder.selection_intent.update(|n| *n += 1);
        self.listing.reset_scroll();
        self.read_position(
            Position {
                start,
                ..Position::default()
            },
            false,
            None,
            after,
        );
    }
}
