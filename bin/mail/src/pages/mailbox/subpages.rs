//! Window-local destinations cover the mailbox and return focus to the invoking control.
use super::Mailbox;
use gds::ui::page::stack::{Entry, Stack};
use zgui::{
    prelude::*,
    view::{NodeId, current_host, focused_node},
};

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) enum Subpage {
    Settings,
    Help,
    Contacts,
    Migration,
}

#[derive(Clone, Copy)]
pub(super) struct Location(RwSignal<Stack<Subpage, NodeId>, LocalStorage>);

impl Location {
    pub(super) fn new() -> Self {
        Self(RwSignal::new_local(Stack::default()))
    }

    pub(super) fn contains_untracked(self, page: Subpage) -> bool {
        self.0
            .with_untracked(|stack| stack.iter().any(|entry| entry.content == page))
    }

    pub(super) fn contains(self, page: Subpage) -> bool {
        self.0
            .with(|stack| stack.iter().any(|entry| entry.content == page))
    }
}

impl Mailbox {
    pub(super) fn subpage(self) -> Option<Subpage> {
        self.location.0.with(|stack| stack.current().copied())
    }

    pub(super) fn subpage_untracked(self) -> Option<Subpage> {
        self.location
            .0
            .with_untracked(|stack| stack.current().copied())
    }

    pub(super) fn open_subpage(self, page: Subpage) {
        if self.subpage_untracked() == Some(page) {
            return;
        }
        if self.location.contains_untracked(page) {
            let focus = self
                .location
                .0
                .try_update(|stack| {
                    let mut focus = None;
                    while stack.current() != Some(&page) {
                        focus = stack.pop()?.return_focus;
                    }
                    focus
                })
                .flatten();
            restore(focus);
        } else {
            let focus = focused_node().get_untracked();
            self.location.0.update(|stack| {
                stack.push(Entry {
                    content: page,
                    return_focus: focus,
                })
            });
        }
    }

    pub(super) fn close_subpage(self) {
        if self.subpage_untracked().is_some() {
            self.location.0.update(Stack::clear);
        }
    }

    pub(super) fn back_from_subpage(self) {
        if self.subpage_untracked() == Some(Subpage::Settings)
            && self.workspace.back_from_accounts()
        {
            return;
        }
        let focus = self
            .location
            .0
            .try_update(|stack| stack.pop()?.return_focus)
            .flatten();
        restore(focus);
    }
}

fn restore(focus: Option<NodeId>) {
    if let (Some(node), Some(host)) = (focus, current_host()) {
        host.focus(node);
    }
}
