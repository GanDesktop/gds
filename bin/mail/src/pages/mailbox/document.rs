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
pub(in crate::pages::mailbox) use files::format_bytes;

use std::{rc::Rc, sync::Arc};

use gds::{
    app::Gds,
    appearance::theme::Mode as ThemeMode,
    i18n::text_untracked as text,
    ui::{
        BannerTone, IconButtonProps, IconName, IconProps, InlineBannerProps, SegmentedControlProps,
        SegmentedOption, SegmentedSize, ToggleSwitchProps, ToggleSwitchSize,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        dialog::register_transient_overlay,
        menu::{AnchoredMenuProps, MenuModel, render_entries},
        page::{PageHeaderProps, PageTitleProps},
    },
};
use zgui::{
    prelude::*,
    reactive::{Memo, UnsyncCallback},
    view::Scoped,
};
use zgui_ui::{PopoverContentProps, overlay::OverlayState};
use zgui_ui_primitives::{Align, Binding, Placement, Side};

use super::compose::Response;
use super::{Mailbox, Mode, PageKey, reader, subject};
use crate::features::render;
use crate::widgets::original_body::{self, OriginalBodyProps};

impl Mailbox {
    pub(super) fn open_passages(self) {
        let intent = self.folder.selection_intent.get_untracked();
        let read = move || {
            if self.folder.selection_intent.get_untracked() != intent || !self.reader_present() {
                return;
            }
            if self.reader.mode.get_untracked() != Mode::Passages {
                self.reader.mode.set(Mode::Passages);
            }
            self.keys.passage_focus.set(true);
        };
        if self.reader.messages.with_untracked(|ms| {
            ms.get(self.reader.selected.get_untracked())
                .is_some_and(|m| m.body_cached)
        }) {
            read();
        } else {
            self.download_then(read);
        }
    }
    pub(super) fn adjust_zoom(self, direction: i8) {
        let value = self.reader.zoom.get_untracked();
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
            self.reader.messages.with_untracked(|messages| {
                if let Some(message) = messages.get(self.reader.selected.get_untracked()) {
                    if !message.body_cached {
                        self.download_selected();
                        return;
                    }
                    self.prepare_compose();
                    self.draft.respond(message, response);
                }
            });
        }
    }

    fn reading_view_popover(self) -> AnyView {
        AnyView::new(Scoped::new(move || {
            let open = RwSignal::new_local(false);
            let anchor = NodeRef::new();
            let open_binding = Binding::controlled(
                Signal::derive_local(move || open.get()),
                move |next: bool| open.set(next),
            );
            let overlay = OverlayState::new(open_binding, false, None)
                .anchored_to(anchor)
                .provide();
            register_transient_overlay(overlay);

            let mode_options = Signal::derive_local(move || {
                vec![
                    SegmentedOption::new("original", text("mail-original")),
                    SegmentedOption::new("simple", text("mail-simple")),
                    SegmentedOption::new("text", text("mail-text")),
                    SegmentedOption::new("passages", text("mail-read-passages")),
                ]
            });
            let current_mode = Signal::derive_local(move || {
                match self.reader.mode.get() {
                    Mode::Original => "original",
                    Mode::Simple => "simple",
                    Mode::Text => "text",
                    Mode::Passages => "passages",
                }
                .to_owned()
            });
            let canvas_options = Signal::derive_local(move || {
                vec![
                    SegmentedOption::new("paper", text("mail-reader-paper-sheet")),
                    SegmentedOption::new("theme", text("mail-reader-follow-theme")),
                ]
            });
            let current_canvas = Signal::derive_local(move || {
                if self.reader.dark_paper_sheet.get() {
                    "paper".to_owned()
                } else {
                    "theme".to_owned()
                }
            });

            let remote_images_binding = Binding::controlled(
                Signal::derive_local(move || self.workspace.layout.get().remote_images),
                move |v: bool| {
                    self.workspace
                        .change(self, crate::features::workspace::Change::RemoteImages(v));
                },
            );
            let current_mode_label = move || {
                text(match self.reader.mode.get() {
                    Mode::Original => "mail-original",
                    Mode::Simple => "mail-simple",
                    Mode::Text => "mail-text",
                    Mode::Passages => "mail-read-passages",
                })
            };

            view! {
                box(class = "mail-reader-view-anchor") {
                    Button(
                        node_ref = anchor,
                        class = "mail-reader-view-trigger",
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Ghost,
                        tooltip = text("mail-reader-view"),
                        a11y:label = text("mail-reader-view"),
                        active = Signal::derive_local(move || open.get()),
                        a11y:has_popup = zgui::vocab::HasPopup::Dialog,
                        a11y:expanded = move || open.get(),
                        on:click = move |_| open.update(|v| *v = !*v),
                    ) {
                        Icon(name = IconName::BookOpen, size = 14.0)
                        text {{current_mode_label}}
                        box(
                            class = "mail-chevron-rot",
                            attr:data-open = move || open.get().then(|| String::from("true")),
                        ) {
                            Icon(name = IconName::ChevronDown, size = 12.0)
                        }
                    }
                    PopoverContent(
                        placement = Placement::new(Side::Bottom, Align::End),
                        class = "mail-reader-view-popover",
                    ) {
                        column(class = "mail-reader-view-panel") {
                            text(class = "mail-reader-view-heading") {{text("mail-reader-view")}}
                            SegmentedControl(
                                options = mode_options,
                                value = current_mode,
                                size = SegmentedSize::Sm,
                                on_change = UnsyncCallback::new(move |val: String| {
                                    let mode = match val.as_str() {
                                        "original" => Mode::Original,
                                        "simple" => Mode::Simple,
                                        "text" => Mode::Text,
                                        _ => Mode::Passages,
                                    };
                                    if mode == Mode::Passages {
                                        self.open_passages();
                                    } else {
                                        self.reader.mode.set(mode);
                                        self.reader.render_notice.set(None);
                                    }
                                }),
                            )
                            column(
                                class = "mail-reader-original-options",
                                class:mail-reader-options-dim = move || self.reader.mode.get() != Mode::Original,
                            ) {
                                text(class = "mail-reader-view-heading") {{text("mail-reader-canvas")}}
                                SegmentedControl(
                                    options = canvas_options,
                                    value = current_canvas,
                                    size = SegmentedSize::Sm,
                                    on_change = UnsyncCallback::new(move |val: String| {
                                        if self.reader.mode.get_untracked() == Mode::Original {
                                            self.workspace.change(
                                                self,
                                                crate::features::workspace::Change::DarkPaperSheet(
                                                    val == "paper",
                                                ),
                                            );
                                        }
                                    }),
                                )
                                row(class = "mail-reader-zoom-row") {
                                    text(class = "mail-reader-view-heading") {{text("mail-reader-remote-images")}}
                                    ToggleSwitch(
                                        checked = remote_images_binding,
                                        size = ToggleSwitchSize::Sm,
                                        disabled = Signal::derive_local(move || self.reader.mode.get() != Mode::Original),
                                        label = text("mail-reader-remote-images"),
                                    )
                                }
                                row(class = "mail-reader-zoom-row") {
                                    text(class = "mail-reader-view-heading") {{text("mail-reader-zoom")}}
                                    row(class = "mail-reader-zoom-controls") {
                                        IconButton(
                                            icon = IconName::ZoomOut,
                                            size = ButtonSize::IconXs,
                                            disabled = Signal::derive_local(move || self.reader.mode.get() != Mode::Original),
                                            label = text("mail-zoom-out"),
                                            on:click = move |_| self.adjust_zoom(-1),
                                        )
                                        Button(
                                            class = "mail-reader-zoom-readout",
                                            size = ButtonSize::Sm,
                                            variant = ButtonVariant::Ghost,
                                            disabled = Signal::derive_local(move || self.reader.mode.get() != Mode::Original),
                                            on:click = move |_| self.adjust_zoom(0),
                                        ) {{move || format!("{}%", self.reader.zoom.get())}}
                                        IconButton(
                                            icon = IconName::ZoomIn,
                                            size = ButtonSize::IconXs,
                                            disabled = Signal::derive_local(move || self.reader.mode.get() != Mode::Original),
                                            label = text("mail-zoom-in"),
                                            on:click = move |_| self.adjust_zoom(1),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }))
    }

    fn reader_action_bar(
        self,
        key: PageKey,
        has_remote: bool,
        cached_tools: Option<(Option<find::Find>, AnyView)>,
    ) -> AnyView {
        let can_split = self.workspace.can_split;
        AnyView::new(view! {
            row(class = "mail-reader-action-bar") {
                row(class = "mail-reader-action-group") {
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Outline,
                        class:mail-reader-reply-icon = move || !can_split.get(),
                        icon = IconName::Reply,
                        tooltip = text("mail-reply"),
                        a11y:label = text("mail-reply"),
                        on:click = move |_| self.respond_current(key, Response::Reply),
                    ) {
                        {move || can_split.get().then(|| text("mail-reply"))}
                    }
                    IconButton(
                        icon = IconName::ReplyAll,
                        size = ButtonSize::IconSm,
                        label = text("mail-reply-all"),
                        on:click = move |_| self.respond_current(key, Response::ReplyAll),
                    )
                    IconButton(
                        icon = IconName::Forward,
                        size = ButtonSize::IconSm,
                        label = text("mail-forward"),
                        on:click = move |_| self.respond_current(key, Response::Forward),
                    )
                }
                {move || (has_remote && self.folder.epoch.get().is_some()).then(|| view! {
                    row(class = "mail-reader-action-group") {
                        box(class = "mail-document-tool-divider", a11y:hidden = true) {}
                        IconButton(
                            icon = IconName::Archive,
                            size = ButtonSize::IconSm,
                            label = text("mail-org-archive"),
                            on:click = move |_| self.organize.quick_archive(self, true),
                        )
                        IconButton(
                            icon = IconName::Trash,
                            size = ButtonSize::IconSm,
                            label = text("mail-org-trash"),
                            on:click = move |_| self.organize.quick_trash(self, true),
                        )
                        IconButton(
                            icon = IconName::Clock,
                            size = ButtonSize::IconSm,
                            label = text("mail-reminder-set"),
                            on:click = move |_| self.reminders.offer(self),
                        )
                    }
                }.into_view())}
                box(class = "mail-reader-spacer") {}
                {cached_tools.map(|(find_opt, overflow_actions)| view! {
                    row(class = "mail-reader-action-group") {
                        {self.reading_view_popover()}
                        {find_opt.map(|find| view! {
                            IconButton(
                                node_ref = find.launcher,
                                icon = IconName::Search,
                                size = ButtonSize::IconSm,
                                label = text("mail-find-in-document"),
                                toggled = Signal::derive_local(move || find.open.get()),
                                on:click = move |_| find.toggle(),
                            )
                        }.into_view())}
                        {overflow_actions}
                    }
                }.into_view())}
            }
        })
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
            let mut menu = MenuModel::new();
            if self.reader.messages.with_untracked(|messages| {
                messages
                    .get(self.reader.selected.get_untracked())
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

            if !self.reader.archived {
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
            menu.item(
                text("mail-ext-actions"),
                None,
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    if self.key() == key {
                        self.reader.messages.with_untracked(|messages| {
                            if let Some(m) = messages.get(self.reader.selected.get_untracked()) {
                                super::extensions::show(self, Some(super::extensions::headers(m)));
                            }
                        });
                    }
                }),
            );
            self.organize.reader_menu(self, &mut menu, open);
            menu.item(
                text("mail-print-message"),
                Some(IconName::Printer),
                gds::ui::Shortcut::parse("Ctrl+P"),
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    preview.print_current();
                }),
            );
            menu.item(
                text("mail-forward-as-attachment"),
                Some(IconName::FileText),
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.respond_current(key, Response::ForwardAsAttachment);
                }),
            );
            menu.separator();
            menu.item(
                text("mail-image-privacy"),
                Some(IconName::Image),
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    self.reader.messages.with_untracked(|list| {
                        if let Some(m) = list.get(self.reader.selected.get_untracked()) {
                            self.privacy.show_message(m)
                        }
                    });
                }),
            );
            menu.checkbox(
                text("mail-links"),
                self.reader.links.get(),
                false,
                UnsyncCallback::new(move |show| self.reader.links.set(show)),
            );
            menu.separator();
            menu.item(
                text("mail-copy"),
                Some(IconName::ClipboardCopy),
                None,
                false,
                false,
                UnsyncCallback::new(move |()| {
                    open.set(false);
                    copy.run(());
                }),
            );
            menu.item(
                text("mail-inspect-source"),
                Some(IconName::FileText),
                None,
                false,
                false,
                UnsyncCallback::new(move |()| {
                    open.set(false);
                    source.with_value(|view| view.show());
                }),
            );
            menu.item(
                text("mail-save-eml"),
                Some(IconName::Download),
                None,
                false,
                false,
                UnsyncCallback::new(move |()| {
                    open.set(false);
                    source.with_value(|view| self.files.save(view.export()));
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
        let messages = self.reader.messages.get_untracked();
        let index = self.reader.selected.get_untracked();
        let Some(message) = messages.get(index) else {
            return AnyView::new(view! {
                column(class = "mail-document-pane", class:mail-hidden = move || self.draft.visible.get()) {
                    row(class = "mail-reader-action-bar") {}
                    {crate::widgets::collection::empty(IconName::FileText, text("mail-empty"), None)}
                }
            });
        };
        self.privacy.verify(self, message);
        let identity_source = Rc::clone(&messages);
        let raw = Arc::clone(&message.raw);
        let links_source = Arc::clone(&raw);
        let title = subject(message);
        let tags = move || {
            self.reader.messages.with(|messages| {
                messages
                    .get(self.reader.selected.get())
                    .and_then(|message| super::organize::chips(&message.labels, true))
            })
        };
        let privacy_source = Rc::clone(&messages);
        let open_privacy = move || {
            if let Some(msg) = privacy_source.get(index) {
                self.privacy.show_message(msg);
            }
        };
        let has_remote = message.remote_id.is_some();
        let envelope = envelope::view(
            self,
            self.ui.display,
            message,
            Signal::derive_local(move || self.privacy.summary(&identity_source[index])),
            open_privacy.clone(),
        );
        let heading = move |title: String, list_controls: Option<AnyView>| {
            view! {
                PageHeader(class = "mail-document-header") {
                    row(class = "mail-document-title-row") {
                        PageTitle(class = "mail-subject") {{title}}
                        {tags}
                        {has_remote.then(|| view! {
                            Button(
                                size = ButtonSize::Xs,
                                variant = ButtonVariant::Ghost,
                                class = "mail-add-label-chip",
                                on:click = move |_| self.organize.quick_labels(self, true),
                            ) {{text("mail-reader-add-label")}}
                        }.into_view())}
                    }
                    {envelope}
                    {list_controls}
                }
            }
        };
        let preview = preview::Preview::new(self);
        if !message.body_cached {
            let attachments = message
                .remote_id
                .map(|(epoch, uid)| attachments::remote::view(self, epoch, uid));
            return AnyView::new(view! {
                column(class = "mail-document-pane", class:mail-hidden = move || self.draft.visible.get()) {
                    {self.reader_action_bar(key, has_remote, None)}
                    column(class = "mail-document-scroll") {
                        column(class = "mail-document") {
                            {heading(title, None)}
                            column(class = "mail-download-body") {
                                text(class = "mail-status") {{text("mail-body-uncached")}}
                                {attachments}
                                row(class = "mail-org-controls") {
                                    Button(size = ButtonSize::Sm, icon = IconName::Download,
                                        on:click = move |_| self.download_selected()) {{text("mail-download-body")}}
                                    Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline, icon = IconName::Archive,
                                        on:click = move |_| self.archive.capture(self)) {{text("mail-local-store")}}
                                    Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost, icon = IconName::Printer,
                                        on:click = move |_| preview.print_current()) {{text("mail-print-message")}}
                                    Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                                        on:click = move |_| self.conversations.show_current(self)) {{text("mail-view-conversation")}}
                                }
                                {preview.view()}
                            }
                        }
                    }
                }
            });
        }
        let source = source::Source::new(Arc::clone(&raw), message.headers().len(), &title);
        let source_handle = StoredValue::new_local(source.clone());
        let only_files = !message.has_plain_part && message.html.is_none();
        let find = find::Find::new(self.reader, self.archive.open, !only_files);
        let picture = UnsyncCallback::new(move |(name, bytes)| {
            preview.picture(crate::features::message_files::Export { name, bytes });
        });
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

        // Keep the mounted document and its scroll position across reading modes and replies.
        let opened = Memo::new(move |previous: Option<&bool>| {
            previous == Some(&true) || (!only_files && self.original_visible())
        });
        let has_external_images = !render::external_origins(&raw)
            .unwrap_or_default()
            .is_empty();
        let show_remote_override = RwSignal::new_local(false);
        let load_remote_images = Memo::new(move |_| {
            !self.offline.get()
                && (self.workspace.layout.get().remote_images || show_remote_override.get())
        });
        let image_route = self
            .account
            .with_value(|a| a.network_route().ok())
            .unwrap_or_default();
        let document_scroll = NodeRef::new();
        let width_probe = NodeRef::new();
        let doc_scroll = document_scroll.observe_scroll();
        let viewport_width = move || {
            let w = doc_scroll.get().scrollport.width.0;
            (w >= 1.0).then(|| {
                let css = original_body::css_px_floor(w, document_scroll.scale().max(1.0));
                format!("{css:.2}px")
            })
        };
        let native_messages = Rc::clone(&messages);
        let body = move || {
            let mode = match self.reader.mode.get() {
                Mode::Original if find.open.get() => Mode::Simple,
                mode => mode,
            };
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
                view! {box(class="mail-native-content", class:mail-native-finding=move||find.open.get(), style:width = viewport_width) {{content}}},
            ))
        };
        let copy = UnsyncCallback::new(move |()| {
            let message = &messages[index];
            let value = if self.reader.mode.get_untracked() == Mode::Text {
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
        let actions = original_body::Actions {
            open_link: UnsyncCallback::new(move |url: String| self.open_link(&url)),
            copy: UnsyncCallback::new(move |value| reader::copy(value, self.status)),
            adjust_zoom: UnsyncCallback::new(move |direction| self.adjust_zoom(direction)),
            failed: UnsyncCallback::new(move |reason| self.reader.render_failed(reason)),
        };
        let overflow_actions = self.message_actions(key, copy, source_handle, preview);
        let source_for_banner = source_handle;
        let find_button = (!only_files).then_some(find);
        let canvas_theme = Signal::derive_local(move || {
            if self.reader.dark_paper_sheet.get() {
                return render::CanvasTheme::LIGHT_PAPER;
            }
            let gds = Gds::current();
            let theme = gds.appearance().theme();
            let dark = theme.mode() == ThemeMode::Dark;
            let colors = theme.colors();
            let to_rgb = |c: zgui::canvas::zgui_color::Color| {
                c.to_space(zgui::canvas::zgui_color::ColorSpace::Srgb)
                    .components()
                    .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
            };
            render::CanvasTheme {
                dark,
                background: to_rgb(colors.surface),
                foreground: to_rgb(colors.surface_foreground),
                link: to_rgb(colors.link),
            }
        });
        AnyView::new(view! {
            column(class = "mail-document-pane", on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                if !self.keys.composing.get_untracked() && !zgui::view::focus_is_text_entry() && ev.modifiers.is_empty() && ev.key == Key::Named(NamedKey::F7) {
                    ev.prevent_default();
                    ev.stop_propagation();
                    if self.reader.mode.get_untracked() == Mode::Passages {
                        self.reader.mode.set(self.workspace.layout.get_untracked().mode);
                    } else {
                        self.open_passages();
                    }
                    return;
                }
                if !self.keys.composing.get_untracked() && (ev.modifiers.held() == Modifiers::CONTROL || ev.modifiers.held() == Modifiers::META) {
                    if ev.key.as_str().is_some_and(|k| k.eq_ignore_ascii_case("f")) && !only_files {
                        ev.prevent_default();
                        ev.stop_propagation();
                        find.show();
                    } else if ev.key.as_str().is_some_and(|k| k.eq_ignore_ascii_case("p")) {
                        ev.prevent_default();
                        ev.stop_propagation();
                        preview.print_current();
                    }
                }
            }, class:mail-hidden = move || self.draft.visible.get()) {
                {self.reader_action_bar(key, has_remote, Some((find_button, overflow_actions)))}
                for _searching in move || find.open.get().then_some(()), key = |_: &()| () {
                    {find.bar(self.reader.mode, self.keys.composing)}
                }
                column(
                    class = "mail-document-scroll",
                    node_ref = document_scroll,
                    on:wheel = move |ev: &mut EventCx<'_, events::Wheel>| {
                        original_body::handle_shift_wheel(document_scroll, ev);
                    },
                ) {
                    column(
                        class = "mail-document",
                        class:mail-document-scrollable = move || doc_scroll.get().scrollport.width.0 >= 1.0,
                        class:mail-original-page = move || find.open.get(),
                    ) {
                        column(class = "mail-document-pinned", style:width = viewport_width) {
                            {heading(title, list_controls)}
                            {invitation}
                            {receipt}
                            {protection}
                            {inspected.map(|notice| view! {
                                box(class = "mail-banner-slot") {
                                    InlineBanner(
                                        tone = BannerTone::Warning,
                                        summary = Signal::stored_local(notice),
                                        actions = AnyView::new(view! {
                                            Button(
                                                size = ButtonSize::Sm,
                                                variant = ButtonVariant::Outline,
                                                on:click = move |_| source_for_banner.with_value(|v| v.show()),
                                            ) {{text("mail-inspect-source")}}
                                        }),
                                    ) {}
                                }
                            }.into_view())}
                            {move || (self.reader.mode.get() == Mode::Simple).then(|| self.reader.render_notice.get()).flatten().map(|notice| view! {
                                box(class = "mail-banner-slot") {
                                    InlineBanner(
                                        tone = BannerTone::Info,
                                        summary = Signal::stored_local(notice),
                                        actions = AnyView::new(view! {
                                            Button(
                                                size = ButtonSize::Sm,
                                                variant = ButtonVariant::Outline,
                                                on:click = move |_| {
                                                    self.reader.render_notice.set(None);
                                                    self.reader.mode.set(Mode::Original);
                                                },
                                            ) {{text("mail-original")}}
                                        }),
                                    ) {}
                                }
                            }.into_view())}
                            {move || (has_external_images && self.original_visible() && !load_remote_images.get()).then(|| view! {
                                box(class = "mail-banner-slot") {
                                    InlineBanner(
                                        tone = BannerTone::Info,
                                        compact = true,
                                        summary = Signal::stored_local(text("mail-remote-images-blocked")),
                                        actions = AnyView::new(view! {
                                            Button(
                                                size = ButtonSize::Sm,
                                                variant = ButtonVariant::Outline,
                                                disabled = Signal::derive_local(move || self.offline.get()),
                                                on:click = move |_| show_remote_override.set(true),
                                            ) {{text("mail-remote-images-load")}}
                                        }),
                                    ) {}
                                }
                            }.into_view())}
                            {move || self.reader.links.get().then(|| self.link_list(&links_source))}
                        }
                        box(class = "mail-reading-well mail-reading-ruler", style:width = viewport_width) {
                            box(class = "mail-paper-sheet mail-reading-ruler-sheet") {
                                box(class = "mail-reading-ruler-inner", node_ref = width_probe) {}
                            }
                        }
                        for remote in move || opened.get().then(|| load_remote_images.get()), key = |remote: &bool| *remote {
                            box(
                                class = "mail-reading-well",
                                class:mail-hidden = move || !(self.original_visible() && !find.open.get()),
                                class:mail-reading-well-paper = move || self.reader.dark_paper_sheet.get(),
                            ) {
                                box(class = "mail-paper-sheet") {
                                    OriginalBody(
                                        raw = Arc::clone(&raw),
                                        scroll_host = document_scroll,
                                        width_host = width_probe,
                                        options = {render::Options {
                                            remote_images: remote,
                                            route: Some(image_route.clone()),
                                        }},
                                        view = {original_body::ViewState {
                                            zoom: self.reader.zoom,
                                            theme: canvas_theme,
                                            visible: Signal::derive_local(move || {
                                                self.original_visible() && !find.open.get()
                                            }),
                                            current: Signal::derive_local(move || {
                                                active_page.get() == key
                                            }),
                                        }},
                                        actions = actions,
                                    )
                                }
                            }
                        }
                        {body}
                        column(class = "mail-document-pinned", style:width = viewport_width) {
                            {attachment_list}
                        }
                        {source.view(self.files, self.status)}
                        {preview.view()}
                    }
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
                    on:click = move |_| self.reader.target.set(Some(url.clone()))) {{label}}
            }.into_view()
        }).collect();
        AnyView::new(view! {
            column(class = "mail-link-list", a11y:label = text("mail-links")) {{rows}}
        })
    }
}
