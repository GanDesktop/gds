//! Reading pane and message-scoped commands.
mod attachments;
mod files;
mod source;
pub(super) use files::FileActions;

use std::{rc::Rc, sync::Arc};

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        menu::{AnchoredMenuProps, MenuModel, render_entries},
        page::PageTitleProps,
        time::{Format, Timestamp},
    },
};
use zgui::{
    prelude::*,
    reactive::{Memo, UnsyncCallback},
};
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectTriggerSize,
    SelectValueProps,
};
use zgui_ui_primitives::{Align, Binding, Placement, Side};

use super::compose::Response;
use super::{Mailbox, Mode, PageKey, reader, subject, webview::MailWebViewProps};
use crate::features::render;

impl Mode {
    const ALL: [Self; 3] = [Self::Original, Self::Simple, Self::Text];

    fn label(self) -> &'static str {
        match self {
            Self::Original => "mail-original",
            Self::Simple => "mail-simple",
            Self::Text => "mail-text",
        }
    }
}

impl Mailbox {
    fn respond_current(self, key: PageKey, response: Response) {
        if self.key() == key {
            self.messages.with_untracked(|messages| {
                if let Some(message) = messages.get(self.selected.get_untracked()) {
                    self.draft.respond(message, response);
                }
            });
        }
    }

    fn modes(self) -> AnyView {
        let selected = Binding::controlled(
            Signal::derive_local(move || self.mode.get().label().to_owned()),
            move |value| {
                if let Some(mode) = Mode::ALL.into_iter().find(|mode| mode.label() == value) {
                    self.render_notice.set(None);
                    self.mode.set(mode);
                }
            },
        );
        AnyView::new(view! {
            Select(value = selected) {
                SelectTrigger(class = "mail-mode-select", size = SelectTriggerSize::Sm,
                    label = text("mail-reading-mode")) {
                    SelectValue()
                }
                SelectContent {
                    {Mode::ALL.map(|mode| {
                        let label = text(mode.label());
                        view! { SelectItem(value = mode.label(), text = label.clone()) {{label}} }.into_view()
                    }).into_iter().collect::<Vec<_>>()}
                }
            }
        })
    }

    fn message_actions(
        self,
        key: PageKey,
        copy: UnsyncCallback<()>,
        source: StoredValue<source::Source, LocalStorage>,
    ) -> AnyView {
        let anchor = NodeRef::new();
        let open = RwSignal::new_local(false);
        let model = move || {
            let (width_label, width_icon) = if self.narrow.get() {
                ("mail-wide", IconName::Maximize2)
            } else {
                ("mail-narrow", IconName::Minimize2)
            };
            let (image_label, image_icon) = if key.remote {
                ("mail-block-remote", IconName::ImageOff)
            } else {
                ("mail-allow-remote", IconName::Image)
            };
            let mut menu = MenuModel::new();
            for (label, icon, response) in [
                (
                    "mail-reply-all",
                    IconName::MessagesSquare,
                    Response::ReplyAll,
                ),
                ("mail-forward", IconName::Redo2, Response::Forward),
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
            menu.item(
                text(width_label),
                Some(width_icon),
                None,
                false,
                false,
                UnsyncCallback::new(move |()| self.narrow.update(|narrow| *narrow = !*narrow)),
            );
            menu.item(
                text(image_label),
                Some(image_icon),
                None,
                false,
                false,
                UnsyncCallback::new(move |()| {
                    self.mode.set(Mode::Original);
                    self.remote.set(!key.remote);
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
        let raw = Arc::clone(&message.raw);
        let links_source = Arc::clone(&raw);
        let title = subject(message);
        let sender = message.sender_label.clone();
        let address = message.sender_address.clone();
        let reply_address = (!message.reply_to.is_empty() && message.from != message.reply_to)
            .then(|| {
                gds::t_untracked!("mail-header-reply-to", address = message.reply_to.as_str())
            });
        let sent_at = message.sent_at;
        if !message.body_cached {
            return AnyView::new(view! {
                column(class = "mail-document") {
                    column(class = "mail-document-header") {
                        PageTitle(class = "mail-subject") {{title}}
                        text(class = "mail-sender") {{sender}}
                    }
                    column(class = "mail-download-body") {
                        text(class = "mail-status") {{text("mail-body-uncached")}}
                        Button(size = ButtonSize::Sm, icon = IconName::Download,
                            on:click = move |_| self.download_selected()) {{text("mail-download-body")}}
                    }
                }
            });
        }
        let source = source::Source::new(Arc::clone(&raw), message.headers().len(), &title);
        let source_handle = StoredValue::new_local(source.clone());
        let attachment_list = attachments::list(&message.attachments, self.files);
        let only_files = !message.has_plain_part && message.html.is_none();
        // Mount lazily, then keep the same Servo session alive across mode changes and replies.
        let opened = Memo::new(move |previous: Option<&bool>| {
            previous == Some(&true) || (!only_files && self.original_visible())
        });
        let native_messages = Rc::clone(&messages);
        let body = move || match self.mode.get() {
            Mode::Original => None,
            Mode::Simple => Some(reader::simplified(&native_messages[index], move |link| {
                self.open_link(link)
            })),
            Mode::Text => Some(reader::plain(&native_messages[index])),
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
            column(class = "mail-document-scroll", class:mail-hidden = move || self.draft.visible.get()) {
                column(class = "mail-document", class:mail-narrow = move || self.narrow.get(),
                    class:mail-original-page = move || self.mode.get() == Mode::Original) {
                    column(class = "mail-document-header") {
                        PageTitle(class = "mail-subject") {{title}}
                        row(class = "mail-document-meta") {
                            column(class = "mail-author") {
                                row(class = "mail-author-line") {
                                    text(class = "mail-sender") {{sender}}
                                    {address.map(|value| view! { text(class = "mail-address") {{value}} })}
                                }
                                {reply_address.map(|value| view! { text(class = "mail-address") {{value}} })}
                                {sent_at.map(|value| view! {
                                    box(class = "mail-date") {{Timestamp::new(Some(value)).format(Format::Absolute)}}
                                })}
                            }
                            row(class = "mail-document-tools") {
                                Button(class = "mail-reply", icon = IconName::Undo2, size = ButtonSize::Sm,
                                    variant = ButtonVariant::Outline, on:click = move |_| self.respond_current(key, Response::Reply)) {{text("mail-reply")}}
                                {self.modes()}
                                {self.message_actions(key, copy, source_handle)}
                            }
                        }
                    }
                    {attachment_list}
                    {move || (self.mode.get() == Mode::Simple).then(|| self.render_notice.get()).flatten().map(|notice| view! {
                        text(class = "mail-status mail-document-notice") {{notice}}
                    })}
                    {move || self.links.get().then(|| self.link_list(&links_source))}
                    for _original in move || opened.get().then_some(()), key = |_: &()| () {
                        MailWebView(raw = Arc::clone(&raw), page = key, active_page = active_page, mail = self)
                    }
                    {body}
                    {source.view(self.files, self.status)}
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
