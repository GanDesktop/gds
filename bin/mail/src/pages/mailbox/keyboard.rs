//! Folder, reader and editor commands run in the window that owns their focus.
mod commands;
use super::{Mailbox, compose::Response, message_list::Neighbor};
use commands::{Command, SECTIONS};
use gds::{
    i18n::text_untracked as text,
    ui::{
        actions::ActionDispatcher,
        help::{ShortcutHeadingProps, ShortcutRowProps, ShortcutSectionProps},
        keytips::has_active_modal_scope,
    },
};
use zgui::{
    prelude::*,
    reactive::{RenderEffect, StoredValue, on_cleanup_local},
    view::{focus_is_text_entry, focused_node},
};

#[derive(Clone, Copy)]
enum EditorFocus {
    Recipient,
    Body,
}

#[derive(Clone, Copy)]
pub(super) struct Keyboard {
    dispatch: StoredValue<ActionDispatcher<Command>, LocalStorage>,
    pub reader: NodeRef,
    pub recipient: NodeRef,
    reader_focus: RwSignal<bool>,
    pub passage_focus: RwSignal<bool>,
    editor_focus: RwSignal<Option<EditorFocus>>,
    pub composing: RwSignal<bool>,
}

impl Keyboard {
    pub(super) fn for_document(self) -> Self {
        Self {
            composing: self.composing,
            ..Self::new()
        }
    }

    pub(super) fn new() -> Self {
        let mut dispatch = ActionDispatcher::new();
        for (_, bindings) in SECTIONS {
            for binding in *bindings {
                dispatch.push(binding.shortcut(), binding.command);
            }
        }
        dispatch.push(
            gds::ui::Shortcut::new(Key::character("f"), Modifiers::META),
            Command::Find,
        );
        Self {
            dispatch: StoredValue::new_local(dispatch),
            reader: NodeRef::new(),
            recipient: NodeRef::new(),
            reader_focus: RwSignal::new(false),
            passage_focus: RwSignal::new(false),
            editor_focus: RwSignal::new(None),
            composing: RwSignal::new(false),
        }
    }
    pub(super) fn install_reader(self, mail: Mailbox) {
        let size = self.reader.observe_border_size();
        let effect = RenderEffect::new(move |_| {
            if self.reader_focus.get()
                && mail.reader.showing_reader.get()
                && size.get().is_some_and(|s| s.height.0 > 0.)
            {
                self.reader.focus();
                self.reader_focus.set(false);
            }
        });
        on_cleanup_local(move || drop(effect));
    }
    pub(super) fn install_editor(self, body: NodeRef, loading: RwSignal<bool>) {
        let effect = RenderEffect::new(move |_| {
            if let Some(target) = self.editor_focus.get()
                && !loading.get()
            {
                let node = match target {
                    EditorFocus::Body => body,
                    EditorFocus::Recipient => self.recipient,
                };
                if node.get().is_some() {
                    node.focus();
                    self.editor_focus.set(None);
                }
            }
        });
        on_cleanup_local(move || drop(effect));
    }
    pub(super) fn reference() -> AnyView {
        let groups = SECTIONS
            .iter()
            .map(|(heading, bindings)| {
                AnyView::new(view! {
                    ShortcutSection {
                        ShortcutHeading(a11y:label=text(heading)) {{text(heading)}}
                        {bindings.iter().map(|binding|AnyView::new(view! {
                            ShortcutRow(label=text(binding.label),shortcut=binding.shortcut())
                        })).collect::<Vec<_>>()}
                    }
                })
            })
            .collect::<Vec<_>>();
        AnyView::new(view! {column(class="mail-guide-shortcuts") {{groups}}})
    }
    pub(super) fn open_row(self, mail: Mailbox, index: usize, modifiers: Modifiers) {
        let _event = zgui::reactive::enter_non_reactive_zone();
        mail.organize.click(mail, index, modifiers);
        if mail.reader.showing_reader.get_untracked() && !mail.organize.in_selection() {
            self.reader_focus.set(true);
        }
    }
    fn back(self, mail: Mailbox) {
        self.reader_focus.set(false);
        self.editor_focus.set(None);
        mail.folder
            .selection_intent
            .update(|i| *i = i.wrapping_add(1));
        mail.show_inbox();
        if mail.has_matches() {
            mail.listing.focus_row(mail.reader.selected.get_untracked());
        }
    }
    fn reply(self, mail: Mailbox, reply: Response) {
        let compose = move || {
            let messages = mail.reader.messages.get_untracked();
            if let Some(message) = messages.get(mail.reader.selected.get_untracked())
                && message.body_cached
            {
                self.editor_focus.set(Some(EditorFocus::Body));
                mail.draft.respond(message, reply);
            }
        };
        if mail.reader.messages.with_untracked(|ms| {
            ms.get(mail.reader.selected.get_untracked())
                .is_some_and(|m| m.body_cached)
        }) {
            compose();
        } else {
            let intent = mail.folder.selection_intent.get_untracked();
            mail.download_then(move || {
                if mail.folder.selection_intent.get_untracked() == intent && mail.is_mail_folder() {
                    compose();
                }
            });
        }
    }
    pub(super) fn key(
        self,
        mail: Mailbox,
        root: NodeRef,
        event: &mut EventCx<'_, events::KeyDown>,
    ) {
        if self.composing.get_untracked() || has_active_modal_scope() {
            return;
        }
        let _event = zgui::reactive::enter_non_reactive_zone();
        let focus = focused_node().get_untracked();
        if focus.is_some_and(|id| !root.contains(id)) {
            return;
        }
        if mail.subpage() == Some(super::Subpage::Settings) {
            gds::ui::settings::handle_page_cycle(event, |previous| {
                mail.workspace.cycle(mail, previous)
            });
        }
        let text_entry = focus_is_text_entry();
        let Some(command) = self
            .dispatch
            .with_value(|d| d.match_event_with_guard(event, event.modifiers, false))
        else {
            return;
        };
        let folder = mail.is_mail_folder();
        let editor = mail.draft.is_editor()
            && !mail.archive.active(mail)
            && !mail.search.is_open()
            && !mail.conversations.is_open();
        let in_list = folder && focus.is_some_and(|id| mail.listing.viewport.contains(id));
        let in_reader = folder && focus.is_some_and(|id| self.reader.contains(id));
        let mail_focus = folder && !text_entry && (in_list || in_reader || focus.is_none());
        match command {
            Command::Quit => {
                if let Some(host) = zgui::reactive::use_local_context::<super::desktop::Host>()
                    && let Err(error) = host.quit()
                {
                    mail.status.set(error.to_string());
                }
            }
            Command::Help => mail.guide.shortcuts(mail),
            Command::Settings => {
                if mail.subpage() != Some(super::Subpage::Settings) {
                    mail.workspace.show(mail);
                }
            }
            Command::Back if mail.subpage().is_some() && !text_entry => mail.back_from_subpage(),
            _ if mail.subpage().is_some() => return,
            Command::Receive
                if folder
                    && mail.account.with_value(|a| a.has_incoming())
                    && !mail.offline.get_untracked() =>
            {
                mail.receive()
            }
            Command::ReadPassages if folder && !text_entry && mail.reader_present() => {
                mail.open_passages()
            }
            // A sync or window layout change can remove the focused row between key events.
            // Enter on the empty focus path belongs to the visible folder's selection.
            Command::Open
                if folder
                    && focus.is_none()
                    && !mail.reader.showing_reader.get_untracked()
                    && !mail.organize.in_selection()
                    && mail.has_matches() =>
            {
                self.open_row(mail, mail.reader.selected.get_untracked(), event.modifiers);
            }
            Command::Search if mail.search.can_focus() => mail.search.focus(),
            Command::Find if mail.reader_present() => {
                mail.reader.find_shortcut.update(|n| *n = n.wrapping_add(1))
            }
            Command::New => {
                self.editor_focus.set(Some(EditorFocus::Recipient));
                mail.compose_new();
            }
            Command::Send if editor && mail.draft.editor_commands_enabled() => {
                mail.draft.send(mail, false)
            }
            Command::FocusList if mail.search.is_open_untracked() => mail.search.focus_first(),
            Command::FocusList if (folder || mail.draft.in_folder()) && mail.has_matches() => {
                self.back(mail)
            }
            Command::Back if editor && !text_entry && mail.draft.editor_commands_enabled() => {
                self.back(mail)
            }
            Command::Back
                if folder
                    && !text_entry
                    && (mail.reader.showing_reader.get_untracked()
                        || mail.organize.in_selection()) =>
            {
                mail.organize.reset();
                if mail.reader.showing_reader.get_untracked()
                    && let Some(state) = mail.profiles.previous_search.get_untracked()
                {
                    self.reader_focus.set(false);
                    mail.search.restore(mail, state);
                } else {
                    self.back(mail);
                }
            }
            Command::PreviousRow | Command::NextRow if in_list && !text_entry => {
                let next = command == Command::NextRow;
                match mail.adjacent(next) {
                    Some(Neighbor::Row(i)) => {
                        mail.folder
                            .selection_intent
                            .update(|n| *n = n.wrapping_add(1));
                        mail.select(i);
                        mail.listing.focus_row(i);
                    }
                    Some(Neighbor::Page(_)) => mail.focus_adjacent_page(next),
                    None => return,
                }
            }
            Command::PreviousMessage | Command::NextMessage if mail_focus => {
                if let Some(next) = mail.adjacent(command == Command::NextMessage) {
                    mail.open_neighbor(next);
                    self.reader_focus.set(true);
                }
            }
            Command::Reply | Command::ReplyAll if mail_focus && !mail.organize.in_selection() => {
                self.reply(
                    mail,
                    if command == Command::Reply {
                        Response::Reply
                    } else {
                        Response::ReplyAll
                    },
                );
            }
            Command::Archive | Command::Trash
                if mail_focus
                    && mail
                        .organize
                        .file_from_keyboard(mail, command == Command::Trash) => {}
            // Row Enter/Space also work with Ctrl/Shift selection. The row owns activation.
            _ => return,
        }
        event.prevent_default();
        event.stop_propagation();
    }
}
impl Mailbox {
    pub(super) fn reader_present(self) -> bool {
        self.subpage().is_none()
            && !self.draft.visible.get_untracked()
            && !self.search.is_open_untracked()
            && !self.conversations.is_open_untracked()
            && (self.archive.open.get_untracked()
                || (!self.single_pane.get_untracked()
                    || self.reader.showing_reader.get_untracked())
                    && self.has_matches())
    }
}
