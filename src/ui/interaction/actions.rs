//! Shared command identities, keystroke defaults, and guarded keyboard dispatch.

use zgui::view::focus_is_text_entry;
use zgui::vocab::{Key, KeyEvent, Modifiers, NamedKey};

use super::shortcut::Shortcut;

/// Core semantic UI commands shared across windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    FocusNotifications,
    CloseNotification,
    CloseAllNotifications,
    Cancel,
}

impl Command {
    /// Every core [`Command`] in canonical menu/help presentation order.
    pub const ALL: [Self; 4] = [
        Self::FocusNotifications,
        Self::CloseNotification,
        Self::CloseAllNotifications,
        Self::Cancel,
    ];

    /// Fluent localization message ID describing this command.
    #[must_use]
    pub const fn label_id(self) -> &'static str {
        match self {
            Self::FocusNotifications => "focus-notifications",
            Self::CloseNotification => "notification-close",
            Self::CloseAllNotifications => "notifications-close-all",
            Self::Cancel => "close",
        }
    }

    /// Default platform-aware [`Shortcut`] bound to this command.
    #[must_use]
    pub fn default_stroke(self) -> Shortcut {
        match self {
            Self::FocusNotifications => Shortcut::new(Key::character("n"), Modifiers::ALT),
            Self::CloseNotification => Shortcut::new(Key::character("x"), Modifiers::ALT),
            Self::CloseAllNotifications => {
                Shortcut::new(Key::character("x"), Modifiers::ALT | Modifiers::SHIFT)
            }
            Self::Cancel => Shortcut::new(Key::Named(NamedKey::Escape), Modifiers::NONE),
        }
    }

    /// Returns `true` when `key` and `modifiers` match this command's default binding.
    #[must_use]
    pub fn matches(self, key: &Key, modifiers: Modifiers) -> bool {
        self.default_stroke().matches(key, modifiers)
    }

    /// Returns `true` when `event` and `modifiers` match this command's default binding.
    #[must_use]
    pub fn matches_event(self, event: &KeyEvent, modifiers: Modifiers) -> bool {
        self.default_stroke().matches_event(event, modifiers)
    }
}

impl Shortcut {
    /// Returns the default shortcut bound to `command`.
    #[must_use]
    pub fn command(command: Command) -> Self {
        command.default_stroke()
    }
}

impl From<Command> for Shortcut {
    fn from(command: Command) -> Self {
        command.default_stroke()
    }
}

/// Ordered keyboard command matcher that honors `!focus_is_text_entry()` for unmodified and
/// `Shift`-only shortcuts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionDispatcher<C = Command> {
    bindings: Vec<(Shortcut, C)>,
}

impl<C: Clone + 'static> Default for ActionDispatcher<C> {
    fn default() -> Self {
        Self::new()
    }
}

impl ActionDispatcher<Command> {
    /// Creates a dispatcher populated with all core [`Command`] bindings.
    #[must_use]
    pub fn commands() -> Self {
        let mut dispatcher = Self::new();
        for command in Command::ALL {
            dispatcher.push(command.default_stroke(), command);
        }
        dispatcher
    }
}

impl<C: Clone + 'static> ActionDispatcher<C> {
    /// Creates an empty dispatcher.
    #[must_use]
    pub fn new() -> Self {
        Self {
            bindings: Vec::new(),
        }
    }

    /// Appends a `(shortcut, command)` binding in builder style.
    #[must_use]
    pub fn with_binding(mut self, shortcut: Shortcut, command: C) -> Self {
        self.bindings.push((shortcut, command));
        self
    }

    /// Appends a `(shortcut, command)` binding.
    pub fn push(&mut self, shortcut: Shortcut, command: C) {
        self.bindings.push((shortcut, command));
    }

    /// Returns the first command matching `event` and `modifiers` while guarding unmodified /
    /// `Shift`-only bindings with `!focus_is_text_entry()`.
    #[must_use]
    pub fn match_event(&self, event: &KeyEvent, modifiers: Modifiers) -> Option<C> {
        self.match_event_with_guard(event, modifiers, focus_is_text_entry())
    }

    /// Pure matching variant accepting an explicit `text_entry_focused` state for callers/tests.
    #[must_use]
    pub fn match_event_with_guard(
        &self,
        event: &KeyEvent,
        modifiers: Modifiers,
        text_entry_focused: bool,
    ) -> Option<C> {
        for (shortcut, command) in &self.bindings {
            if shortcut.requires_non_text_focus() && text_entry_focused {
                continue;
            }
            if shortcut.matches_event(event, modifiers) {
                return Some(command.clone());
            }
        }
        None
    }
}

#[cfg(test)]
mod tests;
