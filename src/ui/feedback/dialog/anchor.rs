use zgui::prelude::*;

/// Focus anchor restored when a modal dialog closes.
#[derive(Clone, Copy, Default)]
pub struct DialogAnchor {
    pub trigger: NodeRef,
}

impl DialogAnchor {
    /// Creates an anchor targeting `trigger`.
    #[must_use]
    pub fn new(trigger: NodeRef) -> Self {
        Self { trigger }
    }

    /// Returns focus to `self.trigger` if bound in the window.
    pub fn restore(self) {
        self.trigger.focus();
    }
}
