//! Locate visible text in the native reading modes. All offsets refer to original UTF-8.
use crate::entities::message::{Group, Node};
use std::{
    cell::{Cell, RefCell},
    ops::Range,
};

use zgui::{
    prelude::*,
    reactive::{RenderEffect, on_cleanup_local},
};

pub(crate) struct Marks {
    needle: String,
    ordinal: usize,
    seen: Cell<usize>,
    run_id: Cell<usize>,
    anchored: Cell<bool>,
    marked: RefCell<Vec<(usize, Range<usize>)>>,
}

impl Marks {
    pub(crate) fn new(query: &str, ordinal: usize) -> Self {
        Self {
            needle: query.to_ascii_lowercase(),
            ordinal,
            seen: Cell::new(0),
            run_id: Cell::new(0),
            anchored: Cell::new(false),
            marked: RefCell::default(),
        }
    }

    pub(crate) fn total(&self) -> usize {
        self.seen.get()
    }

    pub(super) fn active(&self) -> bool {
        !self.needle.is_empty()
    }

    pub(super) fn index_text(&self, text: &str) {
        if self.active() {
            let mut plan = Plan::new(self);
            plan.push(text);
            plan.finish();
        }
    }

    pub(super) fn index_passages<'a>(&self, labels: impl Iterator<Item = &'a str>) {
        if self.active() {
            let mut plan = Plan::new(self);
            for label in labels {
                plan.push(label);
                plan.finish();
            }
        }
    }

    pub(super) fn index_document(
        &self,
        nodes: &[Node],
        caption: impl Fn(&str, &str) -> Option<String>,
    ) {
        if self.active() {
            let mut plan = Plan::new(self);
            for node in nodes {
                plan.visit(node, &caption);
            }
            plan.finish();
        }
    }

    pub(super) fn position(&self) -> usize {
        self.run_id.get()
    }
    pub(super) fn anchor(&self, start: usize) -> Option<AnyView> {
        if self.anchored.get()
            || !self
                .marked
                .borrow()
                .iter()
                .any(|(id, _)| (start..self.position()).contains(id))
        {
            return None;
        }
        self.anchored.set(true);
        Some(scroll_anchor())
    }
    pub(super) fn plain_body(&self, value: &str) -> AnyView {
        self.index_text(value);
        let Some((_, range)) = self.marked.borrow().first().cloned() else {
            return self.run(value);
        };
        let line_start = value[..range.start].rfind('\n').map_or(0, |p| p + 1);
        let line_end = value[range.end..]
            .find('\n')
            .map_or(value.len(), |p| range.end + p);
        let before = value[..line_start]
            .strip_suffix('\n')
            .unwrap_or(&value[..line_start])
            .to_owned();
        let after = value[line_end..]
            .strip_prefix('\n')
            .unwrap_or(&value[line_end..])
            .to_owned();
        self.marked.borrow_mut()[0].1 = range.start - line_start..range.end - line_start;
        let active = self.run(&value[line_start..line_end]);
        let anchor = scroll_anchor();
        AnyView::new(view! {box(class="mail-plain-find-text"){
            {(!before.is_empty()).then(|| AnyView::new(view!{text(class="mail-plain-section") {{before}}}))}
            box(class="mail-plain-section") {{anchor}{active}}
            {(!after.is_empty()).then(|| AnyView::new(view!{text(class="mail-plain-section") {{after}}}))}
        }})
    }
    pub(super) fn run(&self, value: &str) -> AnyView {
        let id = self.run_id.get();
        self.run_id.set(id + 1);
        let selected = self
            .marked
            .borrow()
            .iter()
            .find(|(segment, _)| *segment == id)
            .map(|(_, range)| range.clone());
        let Some(range) = selected else {
            let value = value.to_owned();
            return AnyView::new(view! { text(class="mail-run") {{value}} });
        };
        let (before, hit, after) = (
            value[..range.start].to_owned(),
            value[range.clone()].to_owned(),
            value[range.end..].to_owned(),
        );
        AnyView::new(view! {
            box(class="mail-inline") {
                text(class="mail-run") {{before}}
                text(class="mail-run mail-find-mark") {{hit}}
                text(class="mail-run") {{after}}
            }
        })
    }
}

// A block has a layout rectangle even when the highlighted text is split across inline runs.
fn scroll_anchor() -> AnyView {
    let mark = NodeRef::new();
    let size = mark.observe_border_size();
    let effect = RenderEffect::new(move |_| {
        if size.get().is_some_and(|s| s.height.0 > 0.) {
            mark.scroll_to(ScrollTarget::IntoViewCenter, ScrollBehavior::Instant);
        }
    });
    on_cleanup_local(move || drop(effect));
    AnyView::new(view! {box(class="mail-find-anchor",node_ref=mark){}})
}

struct Plan<'a> {
    marks: &'a Marks,
    text: String,
    // Text runs are indexed in the same order as the native view.
    pieces: Vec<(usize, Range<usize>)>,
    next: usize,
}
impl<'a> Plan<'a> {
    fn new(marks: &'a Marks) -> Self {
        Self {
            marks,
            text: String::new(),
            pieces: Vec::new(),
            next: 0,
        }
    }
    fn push(&mut self, text: &str) {
        let start = self.text.len();
        self.text.push_str(text);
        self.pieces.push((self.next, start..self.text.len()));
        self.next += 1;
    }
    fn finish(&mut self) {
        self.text.make_ascii_lowercase();
        let mut seen = self.marks.total();
        for (start, _) in self.text.match_indices(&self.marks.needle) {
            if seen == self.marks.ordinal {
                let end = start + self.marks.needle.len();
                for (id, r) in &self.pieces {
                    let a = start.max(r.start);
                    let b = end.min(r.end);
                    if a < b {
                        self.marks
                            .marked
                            .borrow_mut()
                            .push((*id, (a - r.start)..(b - r.start)));
                    }
                }
            }
            seen += 1;
        }
        self.marks.seen.set(seen);
        self.text.clear();
        self.pieces.clear();
    }
    fn visit(&mut self, node: &Node, caption: &impl Fn(&str, &str) -> Option<String>) {
        match node {
            Node::Text(value) => self.push(value),
            Node::Break => self.finish(),
            Node::Link(url, nodes) if nodes.is_empty() => self.push(url.as_str()),
            Node::Link(_, nodes) | Node::Group(Group::Inline, _, nodes) => {
                for n in nodes {
                    self.visit(n, caption);
                }
            }
            Node::Group(_, _, nodes) => {
                self.finish();
                for n in nodes {
                    self.visit(n, caption);
                }
                self.finish();
            }
            Node::Table { cells, .. } => {
                self.finish();
                for cell in cells {
                    for n in &cell.nodes {
                        self.visit(n, caption);
                    }
                    self.finish();
                }
            }
            Node::Image { source, alt } => {
                self.finish();
                if let Some(label) = caption(source, alt) {
                    self.push(&label);
                    self.finish();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::message::{Document, Message};

    #[test]
    fn each_mode_counts_its_own_body_and_retains_the_offsets_of_split_chinese() {
        let message = Message::parse(include_bytes!("../../../tests/reader-find.eml")).unwrap();
        let Document(nodes) = message.html.as_ref().unwrap();
        let html = Marks::new("预约", 1);
        html.index_document(nodes, |_, _| None);
        assert_eq!(html.total(), 3);
        // The second hit crosses the author’s bold element. Both UTF-8 text runs are marked.
        assert_eq!(
            html.marked
                .borrow()
                .iter()
                .map(|(_, r)| r.len())
                .collect::<Vec<_>>(),
            [3, 3]
        );
        let plain = Marks::new("预约", 1);
        plain.index_text(&message.text);
        assert_eq!(plain.total(), 2);
        let plain_range = plain.marked.borrow()[0].1.clone();
        assert_eq!(&message.text[plain_range], "预约");
        let literal = Marks::new("[*.]", 0);
        literal.index_document(nodes, |_, _| None);
        assert_eq!(literal.total(), 1);
    }
}
