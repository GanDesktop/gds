//! The help page and dispatch table use the same keybindings.
use gds::ui::Shortcut;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Command {
    Help,
    Settings,
    Quit,
    New,
    Search,
    FocusList,
    Find,
    ReadPassages,
    Receive,
    PreviousRow,
    NextRow,
    Open,
    Back,
    PreviousMessage,
    NextMessage,
    Reply,
    ReplyAll,
    Archive,
    Trash,
    Send,
}

pub(super) struct Binding {
    pub command: Command,
    pub label: &'static str,
    chord: &'static str,
}
impl Binding {
    const fn new(command: Command, label: &'static str, chord: &'static str) -> Self {
        Self {
            command,
            label,
            chord,
        }
    }
    pub fn shortcut(&self) -> Shortcut {
        Shortcut::parse(self.chord).expect("built-in mail shortcut")
    }
}

use Command::*;
pub(super) const SECTIONS: &[(&str, &[Binding])] = &[
    (
        "mail-keys-workspace",
        &[
            Binding::new(Help, "mail-keys-title", "F1"),
            Binding::new(Settings, "mail-settings-title", "Ctrl+,"),
            Binding::new(New, "mail-compose", "Ctrl+N"),
            Binding::new(Search, "mail-keys-search", "Ctrl+K"),
            Binding::new(FocusList, "mail-keys-focus", "F6"),
            Binding::new(Quit, "mail-work-quit", "Ctrl+Q"),
            Binding::new(Receive, "mail-receive", "F5"),
        ],
    ),
    (
        "mail-keys-inbox",
        &[
            Binding::new(PreviousRow, "mail-keys-up", "Up"),
            Binding::new(NextRow, "mail-keys-down", "Down"),
            Binding::new(Open, "mail-keys-open", "Enter"),
            Binding::new(Back, "mail-keys-back", "Esc"),
            Binding::new(PreviousMessage, "mail-previous", "Alt+Up"),
            Binding::new(NextMessage, "mail-next", "Alt+Down"),
            Binding::new(Find, "mail-find-in-document", "Ctrl+F"),
            Binding::new(ReadPassages, "mail-read-passages", "F7"),
            Binding::new(Reply, "mail-reply", "Ctrl+R"),
            Binding::new(ReplyAll, "mail-reply-all", "Ctrl+Shift+R"),
            Binding::new(Archive, "mail-org-archive", "A"),
            Binding::new(Trash, "mail-org-trash", "Delete"),
        ],
    ),
    (
        "mail-compose",
        &[Binding::new(Send, "mail-send-now", "Ctrl+Enter")],
    ),
];
