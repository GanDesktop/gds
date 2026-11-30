//! Reading pane and message-scoped commands.
mod attachments;
mod calendar;
mod envelope;
mod files;
pub(super) mod find;
mod mailing_list;
pub(super) mod preview;
mod protection;
mod receipts;
mod source;
pub(super) use files::FileActions;

use std::{rc::Rc, sync::Arc};

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        menu::{AnchoredMenuProps, MenuEntry, MenuModel, render_entries},
        page::PageTitleProps,
    },
};
use zgui::{
    prelude::*,
    reactive::{Memo, UnsyncCallback},
};
use zgui_ui_primitives::{Align, Placement, Side};

use super::compose::Response;
use super::{Mailbox, Mode, PageKey, reader, subject, webview::MailWebViewProps};
use crate::features::render;

impl Mode {
    const ALL: [Self; 4] = [Self::Original, Self::Simple, Self::Text, Self::Passages];

    fn label(self) -> &'static str {
        match self {
            Self::Original => "mail-original",
            Self::Simple => "mail-simple",
            Self::Text => "mail-text",
            Self::Passages => "mail-read-passages",
        }
    }
}

impl Mailbox {
    pub(super) fn open_passages(self) {
        let intent = self.selection_intent.get_untracked();
        let read = move || {
            if self.selection_intent.get_untracked() != intent || !self.reader_present() {
                return;
            }
            if self.mode.get_untracked() != Mode::Passages {
                self.mode.set(Mode::Passages);
            }
            self.keys.passage_focus.set(true);
        };
        if self.messages.with_untracked(|ms| {
            ms.get(self.selected.get_untracked())
                .is_some_and(|m| m.body_cached)
        }) {
            read();
        } else {
            self.download_then(read);
        }
    }
    pub(super) fn adjust_zoom(self, direction: i8) {
        let value = self.zoom.get_untracked();
        let next = match direction {
            -1 => value.saturating_sub(25).max(50),
            1 => value.saturating_add(25).min(300),
            _ => 100,
        };
        self.workspace
            .change(self, crate::features::workspace::Change::Zoom(next));
    }

    fn respond_current(self, key: PageKey, response: Response) {
        if self.key() == key {
            self.messages.with_untracked(|messages| {
                if let Some(message) = messages.get(self.selected.get_untracked()) {
                    self.draft.respond(message, response);
                }
            });
        }
    }

    fn message_actions(
        self,
        key: PageKey,
        copy: UnsyncCallback<()>,
        source: StoredValue<source::Source, LocalStorage>,
        preview: preview::Preview,
    ) -> AnyView {
        let anchor = NodeRef::new();
        let open = RwSignal::new_local(false);
        let model = move || {
            let (image_label, image_icon) = if key.remote {
                ("mail-block-remote", IconName::ImageOff)
            } else {
                ("mail-allow-remote", IconName::Image)
            };
            let mut menu = MenuModel::new();
            if self.messages.with_untracked(|messages| {
                messages
                    .get(self.selected.get_untracked())
                    .is_some_and(|m| m.remote_id.is_some())
            }) {
                menu.item(
                    text("mail-view-conversation"),
                    Some(IconName::MessagesSquare),
                    None,
                    false,
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        self.conversations.show_current(self);
                    }),
                );
            }

            if !self.local_original {
                menu.item(
                    text("mail-local-store"),
                    Some(IconName::Archive),
                    None,
                    false,
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        self.archive.capture(self);
                    }),
                );
            }
            if self.epoch.get().is_some()
                && self.messages.with(|m| {
                    m.get(self.selected.get())
                        .is_some_and(|m| m.remote_id.is_some())
                })
            {
                menu.item(
                    text("mail-reminder-set"),
                    Some(IconName::Clock),
                    None,
                    false,
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        self.reminders.offer(self);
                    }),
                );
            }
            menu.item(
                text("mail-ext-actions"),
                None,
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    if self.key() == key {
                        self.messages.with_untracked(|messages| {
                            if let Some(m) = messages.get(self.selected.get_untracked()) {
                                super::extensions::show(self, Some(super::extensions::headers(m)));
                            }
                        });
                    }
                }),
            );
            self.organize.reader_menu(self, &mut menu, open);
            menu.item(
                text("mail-print-message"),
                None,
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    preview.print_current();
                }),
            );
            for (label, icon, response) in [
                (
                    "mail-reply-all",
                    IconName::MessagesSquare,
                    Response::ReplyAll,
                ),
                (
                    "mail-forward-as-attachment",
                    IconName::FileText,
                    Response::ForwardAsAttachment,
                ),
            ] {
                menu.item(
                    text(label),
                    Some(icon),
                    None,
                    false,
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        self.respond_current(key, response);
                    }),
                );
            }
            menu.separator();
            let mut reading = MenuModel::new();
            for mode in Mode::ALL {
                reading.checkbox(
                    text(mode.label()),
                    self.mode.get() == mode,
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        self.render_notice.set(None);
                        self.mode.set(mode);
                        if mode == Mode::Passages {
                            self.keys.passage_focus.set(true);
                        }
                    }),
                );
            }
            reading.separator();
            for (label, step) in [
                ("mail-zoom-in", 1),
                ("mail-zoom-out", -1),
                ("mail-zoom-reset", 0),
            ] {
                let value = self.zoom.get();
                let disabled = self.mode.get() != Mode::Original
                    || match step {
                        -1 => value == 50,
                        1 => value == 300,
                        _ => value == 100,
                    };
                reading.item(
                    text(label),
                    None,
                    None,
                    disabled,
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        self.adjust_zoom(step);
                    }),
                );
            }
            menu.push(MenuEntry::Submenu {
                label: text("mail-reading-mode"),
                icon: Some(IconName::BookOpen),
                entries: reading.entries,
            });
            menu.item(
                text(image_label),
                Some(image_icon),
                None,
                false,
                false,
                UnsyncCallback::new(move |()| {
                    self.mode.set(Mode::Original);
                    self.choose_images(key);
                }),
            );
            menu.item(
                text("mail-image-privacy"),
                Some(IconName::Image),
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.messages.with_untracked(|list| {
                        if let Some(m) = list.get(self.selected.get_untracked()) {
                            self.privacy.show_message(m)
                        }
                    });
                }),
            );
            menu.checkbox(
                text("mail-links"),
                self.links.get(),
                false,
                UnsyncCallback::new(move |show| self.links.set(show)),
            );
            menu.separator();
            menu.item(
                text("mail-copy"),
                Some(IconName::ClipboardCopy),
                None,
                false,
                false,
                copy,
            );
            menu.item(
                text("mail-inspect-source"),
                Some(IconName::FileText),
                None,
                false,
                false,
                UnsyncCallback::new(move |()| source.with_value(|view| view.show())),
            );
            menu.item(
                text("mail-save-eml"),
                Some(IconName::Download),
                None,
                false,
                false,
                UnsyncCallback::new(move |()| {
                    source.with_value(|view| self.files.save(view.export()))
                }),
            );
            render_entries(menu.entries)
        };
        AnyView::new(view! {
            box {
                IconButton(node_ref = anchor, icon = IconName::Ellipsis,
                    label = text("mail-message-actions"), size = ButtonSize::IconSm,
                    active = Signal::derive_local(move || open.get()),
                    a11y:has_popup = zgui::vocab::HasPopup::Menu, a11y:expanded = move || open.get(),
                    on:click = move |_| open.update(|open| *open = !*open)) {}
                AnchoredMenu(anchor = anchor, open = open, placement = Placement::new(Side::Bottom, Align::End)) {
                    {model()}
                }
            }
        })
    }

    pub(super) fn page(self, key: PageKey, active_page: Memo<PageKey>) -> AnyView {
        let messages = self.messages.get_untracked();
        let index = self.selected.get_untracked();
        let Some(message) = messages.get(index) else {
            return AnyView::new(view! {
                text(class = "mail-empty", class:mail-hidden = move || self.draft.visible.get()) {{text("mail-empty")}}
            });
        };
        self.privacy.verify(self, message);
        let identity_source = Rc::clone(&messages);
        let raw = Arc::clone(&message.raw);
        let links_source = Arc::clone(&raw);
        let title = subject(message);
        let tags = move || {
            self.messages.with(|messages| {
                messages
                    .get(self.selected.get())
                    .and_then(|message| super::organize::chips(&message.labels, true))
            })
        };
        let envelope = envelope::view(
            self.ui.display,
            message,
            Signal::derive_local(move || self.privacy.summary(&identity_source[index])),
        );
        let previous = self.neighbor(false);
        let next = self.neighbor(true);
        let preview = preview::Preview::new(self);
        if !message.body_cached {
            let attachments = message
                .remote_id
                .map(|(epoch, uid)| attachments::remote::view(self, epoch, uid));
            return AnyView::new(view! {
                column(class = "mail-document") {
                    column(class = "mail-document-header") {
                        PageTitle(class = "mail-subject") {{title}}
                        {tags}
                        {envelope}
                    }
                    row(class = "mail-document-tools") {
                        box(class = "mail-reader-spacer") {}
                        IconButton(icon=IconName::ChevronUp,size=ButtonSize::IconSm,label=text("mail-previous"),disabled=Signal::derive_local(move || previous.get().is_none()),
                            on:click=move |_| { if let Some(i)=previous.get_untracked(){self.open_neighbor(i);} })
                        IconButton(icon=IconName::ChevronDown,size=ButtonSize::IconSm,label=text("mail-next"),disabled=Signal::derive_local(move || next.get().is_none()),
                            on:click=move |_| { if let Some(i)=next.get_untracked(){self.open_neighbor(i);} })
                    }
                    column(class = "mail-download-body") {
                        text(class = "mail-status") {{text("mail-body-uncached")}}
                        {attachments}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|preview.print_current()) {{text("mail-print-message")}}
                        {preview.view()}
                        Button(size = ButtonSize::Sm, icon = IconName::Download,
                            on:click = move |_| self.download_selected()) {{text("mail-download-body")}}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,icon=IconName::Archive,on:click=move |_|self.archive.capture(self)) {{text("mail-local-store")}}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.conversations.show_current(self)) {{text("mail-view-conversation")}}
                    }
                }
            });
        }
        let source = source::Source::new(Arc::clone(&raw), message.headers().len(), &title);
        let source_handle = StoredValue::new_local(source.clone());
        let only_files = !message.has_plain_part && message.html.is_none();
        let find = find::Find::new(self, !only_files);
        let picture = UnsyncCallback::new(move |(name, bytes)| {
            preview.picture(crate::features::message_files::Export { name, bytes });
        });
        let tools = NodeRef::new();
        let tools_width = tools.observe_border_size();
        let invitation = calendar::view(self, message);
        let receipt = receipts::view(self, message);
        let protection = protection::view(self, message);
        let list_controls = mailing_list::view(self, message);
        // Protocol envelope parts are represented by the protection card. Real attachments
        // become available with the verified or decrypted content.
        let attachment_list = protection
            .is_none()
            .then(|| attachments::list(message, self.files, preview));
        let notices = message
            .issues
            .iter()
            .map(|issue| {
                use crate::entities::message::mime::Issue;
                text(match issue {
                    Issue::InvalidPart => "mail-mime-invalid",
                    Issue::StructureLimit => "mail-mime-structure",
                    Issue::TextLimit => "mail-mime-text-limit",
                    Issue::InvalidText => "mail-mime-transfer",
                    Issue::Charset => "mail-mime-charset",
                    Issue::ImageLimit => "mail-mime-image",
                })
            })
            .collect::<Vec<_>>()
            .join(" ");
        let inspected = (!notices.is_empty()).then_some(notices);

        // Mount lazily, then keep the same Servo session alive across mode changes and replies.
        let opened = Memo::new(move |previous: Option<&bool>| {
            previous == Some(&true) || (!only_files && self.original_visible())
        });
        let native_messages = Rc::clone(&messages);
        let body = move || {
            let mode = self.mode.get();
            if mode == Mode::Original || (only_files && mode != Mode::Passages) {
                return None;
            }
            let (revision, query, ordinal) = find.request();
            let marks = crate::widgets::message_body::Marks::new(&query, ordinal);
            let content = match mode {
                Mode::Passages => crate::widgets::message_body::read_passages(
                    &native_messages[index],
                    &marks,
                    self.keys.passage_focus,
                    move |href| self.open_link(href),
                ),
                Mode::Simple => {
                    reader::simplified(&native_messages[index], &marks, picture, move |link| {
                        self.open_link(link)
                    })
                }
                _ => reader::plain(&native_messages[index], &marks),
            };
            let total = marks.total();
            find.result(
                revision,
                if total > 0 {
                    ordinal.min(total - 1) + 1
                } else {
                    0
                },
                total,
            );
            Some(AnyView::new(
                view! {box(class="mail-native-content", class:mail-native-finding=move||find.open.get()) {{content}}},
            ))
        };
        let copy = UnsyncCallback::new(move |()| {
            let message = &messages[index];
            let value = if self.mode.get_untracked() == Mode::Text {
                message.text.clone()
            } else {
                message
                    .html
                    .as_ref()
                    .map(|h| h.plain())
                    .unwrap_or_else(|| message.text.clone())
            };
            reader::copy(value, self.status);
        });
        AnyView::new(view! {
            column(class = "mail-document-scroll",on:key_down=move|ev:&mut EventCx<'_,events::KeyDown>| {
                if !self.keys.composing.get_untracked() && !zgui::view::focus_is_text_entry() && ev.modifiers.is_empty() && ev.key==Key::Named(NamedKey::F7) {
                    ev.prevent_default();ev.stop_propagation();self.open_passages();return;
                }
                if !self.keys.composing.get_untracked() && (ev.modifiers.held() == Modifiers::CONTROL || ev.modifiers.held() == Modifiers::META) && ev.key.as_str().is_some_and(|key|key.eq_ignore_ascii_case("f")) && !only_files {
                    ev.prevent_default();ev.stop_propagation();find.show();
                }
            }, class:mail-hidden = move || self.draft.visible.get()) {
                column(class = "mail-document",
                    class:mail-original-page = move || self.mode.get() == Mode::Original || find.open.get()) {
                    column(class = "mail-document-header") {
                        PageTitle(class = "mail-subject") {{title}}
                        {tags}
                        {envelope}
                        {list_controls}
                    }
                    row(node_ref=tools, class = "mail-document-tools",
                        class:mail-reader-tools-compact=move || tools_width.get().is_some_and(|size| size.width.0 < 420.)) {
                        Button(class="mail-reader-action", icon=IconName::Undo2, size=ButtonSize::Sm,
                            tooltip=text("mail-reply"), a11y:label=text("mail-reply"),
                            variant=ButtonVariant::Outline, on:click=move |_| self.respond_current(key, Response::Reply)) {
                            text(class="mail-reader-action-label") {{text("mail-reply")}}
                        }
                        Button(class="mail-reader-action", icon=IconName::Redo2, size=ButtonSize::Sm,
                            tooltip=text("mail-forward"), a11y:label=text("mail-forward"),
                            variant=ButtonVariant::Ghost, on:click=move |_| self.respond_current(key, Response::Forward)) {
                            text(class="mail-reader-action-label") {{text("mail-forward")}}
                        }
                        box(class = "mail-reader-spacer") {}
                        IconButton(icon = IconName::ChevronUp, size = ButtonSize::IconSm, label = text("mail-previous"),
                            disabled = Signal::derive_local(move || previous.get().is_none()),
                            on:click = move |_| { if let Some(i) = previous.get_untracked() { self.open_neighbor(i); } })
                        IconButton(icon = IconName::ChevronDown, size = ButtonSize::IconSm, label = text("mail-next"),
                            disabled = Signal::derive_local(move || next.get().is_none()),
                            on:click = move |_| { if let Some(i) = next.get_untracked() { self.open_neighbor(i); } }) {}
                        box(class="mail-document-tool-divider",a11y:hidden=true) {}
                        {(!only_files).then(|| AnyView::new(view! {
                            IconButton(node_ref=find.launcher,icon=IconName::Search,size=ButtonSize::IconSm,label=text("mail-find-in-document"),on:click=move |_|find.show())
                        }))}
                        {self.message_actions(key, copy, source_handle, preview)}
                    }
                    for _searching in move || find.open.get().then_some(()), key = |_: &()| () {
                        {find.bar(self.mode, self.keys.composing)}
                    }
                    {invitation}
                    {receipt}
                    {protection}
                    {attachment_list}
                    {inspected.map(|notice| view! {text(class="mail-status mail-document-notice") {{notice}}})}
                    {move || (self.mode.get() == Mode::Simple).then(|| self.render_notice.get()).flatten().map(|notice| view! {
                        text(class = "mail-status mail-document-notice") {{notice}}
                    })}
                    {move || self.links.get().then(|| self.link_list(&links_source))}
                    for _original in move || opened.get().then_some(()), key = |_: &()| () {
                        MailWebView(raw = Arc::clone(&raw), page = key, active_page = active_page, mail = self, find=find, preview=preview)
                    }
                    {body}
                    {source.view(self.files, self.status)}
                    {preview.view()}
                }
            }
        })
    }

    fn link_list(self, raw: &[u8]) -> AnyView {
        let urls = render::links(raw).unwrap_or_default();
        if urls.is_empty() {
            return AnyView::new(
                view! { text(class = "mail-status mail-document-notice") {{text("mail-no-links")}} },
            );
        }
        let rows: Vec<_> = urls.into_iter().map(|url| {
            let label = url.clone();
            view! {
                Button(class = "mail-link-item", size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                    on:click = move |_| self.target.set(Some(url.clone()))) {{label}}
            }.into_view()
        }).collect();
        AnyView::new(view! {
            column(class = "mail-link-list", a11y:label = text("mail-links")) {{rows}}
        })
    }
}
