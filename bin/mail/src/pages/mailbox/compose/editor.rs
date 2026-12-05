use super::Draft;
use crate::features::draft::text::History;
use std::ops::Range;
use zgui::{prelude::*, reactive::StoredValue};

#[derive(Clone, Copy)]
pub(super) struct Editor {
    pub node: NodeRef,
    pub draft: Draft,
    history: StoredValue<History, LocalStorage>,
}
impl Editor {
    pub fn new(draft: Draft) -> Self {
        Self {
            node: NodeRef::new(),
            draft,
            history: StoredValue::new_local(History::default()),
        }
    }
    fn write(self, body: String, range: Range<usize>, focus: bool) {
        self.draft.binding(self.draft.form.body).write(body.clone());
        self.node.set_value(&body);
        if focus {
            self.node.focus();
        }
        self.node.set_selection(range);
    }
    pub fn key(self, ev: &mut EventCx<'_, events::KeyDown>) {
        if !(ev.modifiers.control() || ev.modifiers.meta()) || ev.modifiers.alt() {
            return;
        }
        let Some(key) = ev.key.as_str() else {
            return;
        };
        if !key.eq_ignore_ascii_case("z") && !key.eq_ignore_ascii_case("y") {
            return;
        }
        let redo = ev.modifiers.shift() || key.eq_ignore_ascii_case("y");
        let body = self.draft.form.body.get_untracked();
        if let Some((value, range)) = self
            .history
            .try_update_value(|h| h.step(body, redo))
            .flatten()
        {
            ev.prevent_default();
            ev.stop_propagation();
            self.write(value, range, true);
        }
    }
    pub fn replace(self, range: Range<usize>, value: String, focus: bool) {
        let body = self.draft.form.body.get_untracked();
        if let Some((body, caret)) = self
            .history
            .try_update_value(|h| h.insert(body, range, value))
        {
            self.write(body, caret, focus);
        }
    }
}
