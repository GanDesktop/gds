mod images;
mod preview;

use super::{Draft, editor::Editor, text};
use crate::{
    entities::rich_body::{self, Format, Fragment, Span, Style},
    features::draft::text::selection,
};
use gds::ui::{
    IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant, IconButtonProps},
    dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
    field::InputFieldProps,
};
use std::ops::Range;
use uuid::Uuid;
use zgui::prelude::*;

#[derive(Clone)]
struct Selection {
    id: Uuid,
    text: String,
    range: Range<usize>,
}

#[derive(Clone, Copy)]
pub(super) struct Controls {
    editor: Editor,
    open: RwSignal<bool>,
    linking: RwSignal<bool, LocalStorage>,
    preview: RwSignal<bool, LocalStorage>,
    target: RwSignal<Option<Selection>, LocalStorage>,
    label: RwSignal<String, LocalStorage>,
    url: RwSignal<String, LocalStorage>,
    notice: RwSignal<String>,
    samples: RwSignal<std::collections::HashMap<Uuid, zgui_image::ImageBytes>, LocalStorage>,
}

impl Draft {
    pub(super) fn prune_images(self) {
        self.form.format.with_untracked(|format| {
            let valid = |a: &crate::entities::attachment::Attachment| {
                a.inline.is_none_or(|id| format.uses(id))
            };
            if self
                .form
                .attachments
                .with_untracked(|items| items.iter().any(|a| !valid(a)))
            {
                self.form.attachments.update(|items| items.retain(valid));
            }
        });
    }
}

impl Controls {
    pub fn new(editor: Editor) -> Self {
        Self {
            editor,
            open: RwSignal::new(!editor.draft.form.format.get_untracked().is_empty()),
            linking: RwSignal::new_local(false),
            preview: RwSignal::new_local(false),
            target: RwSignal::new_local(None),
            label: RwSignal::new_local(String::new()),
            url: RwSignal::new_local(String::new()),
            notice: RwSignal::new(String::new()),
            samples: RwSignal::new_local(Default::default()),
        }
    }
    fn draft(self) -> Draft {
        self.editor.draft
    }
    fn selection(self) -> Selection {
        let d = self.draft();
        let text = d.form.body.get_untracked();
        let range = selection(&text, self.editor.node.selection());
        Selection {
            id: d.local.active.get_untracked(),
            text,
            range,
        }
    }
    fn valid(self, t: &Selection) -> bool {
        self.draft().local.active.try_get_untracked() == Some(t.id)
            && self.draft().form.body.try_with_untracked(|s| s == &t.text) == Some(true)
    }
    fn replace(self, t: Selection, fragment: Fragment) {
        if !self.valid(&t) {
            self.notice.try_update(|v| *v = text("mail-rich-changed"));
            return;
        }
        let d = self.draft();
        let start = t.range.start;
        let end = start + fragment.body.len();
        let mut body = t.text;
        body.replace_range(t.range.clone(), &fragment.body);
        d.form.format.update(|f| {
            f.replaced(t.range, fragment.body.len());
            f.insert(start, fragment.format);
        });
        d.form.body.set(body.clone());
        d.prune_images();
        d.edited();
        self.editor.node.set_value(&body);
        self.editor.node.focus();
        self.editor.node.set_selection(end..end);
        self.notice.set(String::new());
    }
    fn mark(self, style: Style) {
        let mut t = self.selection();
        if matches!(style, Style::Bullets | Style::Numbers) {
            let end = if t.range.end > t.range.start && t.text[..t.range.end].ends_with('\n') {
                t.range.end - 1
            } else {
                t.range.end
            };
            t.range.start = t.text[..t.range.start].rfind('\n').map_or(0, |i| i + 1);
            t.range.end = end + t.text[end..].find('\n').unwrap_or(t.text.len() - end);
        }
        if t.range.is_empty() {
            self.notice.set(text("mail-rich-select"));
            return;
        }
        self.draft()
            .form
            .format
            .update(|f| f.apply(t.range.clone(), style));
        self.draft().edited();
        self.notice.set(text("mail-rich-applied"));
        self.editor.node.focus();
        self.editor.node.set_selection(t.range);
    }
    fn link(self) {
        let mut s = self.selection();
        let prior = self.draft().form.format.with_untracked(|f| {
            f.span(&s.range, |style| matches!(style, Style::Link(_)))
                .cloned()
        });
        let mut href = String::new();
        if let Some(span) = prior
            && let Style::Link(value) = span.style
        {
            s.range = span.range;
            href = value;
        }
        self.label.set(s.text[s.range.clone()].to_owned());
        self.url.set(href);
        self.target.set(Some(s));
        self.notice.set(String::new());
        self.linking.set(true);
    }
    fn save_link(self, remove: bool) {
        let Some(t) = self.target.get_untracked() else {
            return;
        };
        if !self.valid(&t) {
            self.linking.set(false);
            self.notice.set(text("mail-rich-changed"));
            return;
        }
        if remove {
            self.draft().form.format.update(|f| {
                f.0.retain(|s| !(matches!(s.style, Style::Link(_)) && s.range == t.range))
            });
            self.draft().edited();
        } else {
            let Some(href) = rich_body::link(&self.url.get_untracked()) else {
                self.notice.set(text("mail-rich-bad-link"));
                return;
            };
            let mut label = self.label.get_untracked();
            if label.is_empty() {
                label = href.clone();
            }
            if label == t.text[t.range.clone()] {
                self.draft().form.format.update(|f| {
                    f.0.retain(|s| !(matches!(s.style, Style::Link(_)) && s.range == t.range));
                    f.apply(t.range.clone(), Style::Link(href));
                });
                self.draft().edited();
            } else {
                let len = label.len();
                self.replace(
                    t,
                    Fragment {
                        body: label,
                        format: Format(vec![Span {
                            range: 0..len,
                            style: Style::Link(href),
                        }]),
                    },
                );
            }
        }
        self.notice.set(String::new());
        self.linking.set(false);
        self.editor.node.focus();
    }
    fn paste(self) {
        let Some(clipboard) = try_use_clipboard() else {
            self.notice.set(text("mail-rich-paste-error"));
            return;
        };
        let t = self.selection();
        let read = clipboard.read_mime(
            ClipboardKind::Standard,
            vec![
                "text/html".into(),
                "text/plain;charset=utf-8".into(),
                "text/plain".into(),
            ],
            rich_body::paste::MAX_BYTES,
        );
        self.draft().tasks.with_owner(|| {
            drop(zgui::task::spawn_local(async move {
                let result = async {
                    let offer = read
                        .await?
                        .ok_or_else(|| anyhow::anyhow!("Empty clipboard"))?;
                    let part = offer
                        .entries
                        .first()
                        .ok_or_else(|| anyhow::anyhow!("No HTML or text"))?;
                    let source = std::str::from_utf8(&part.bytes)?;
                    if part.mime_type.eq_ignore_ascii_case("text/html") {
                        rich_body::paste::html(source)
                    } else {
                        Ok(Fragment {
                            body: source.to_owned(),
                            ..Fragment::default()
                        })
                    }
                }
                .await;
                if self.open.try_get_untracked().is_none() {
                    return;
                }
                match result {
                    Ok(fragment) => self.replace(t, fragment),
                    Err(e) => self
                        .notice
                        .set(format!("{} · {e}", text("mail-rich-paste-error"))),
                }
            }))
        });
    }
    pub fn paste_key(self, ev: &mut EventCx<'_, events::KeyDown>) -> bool {
        if self.open.get_untracked()
            && (ev.modifiers.control() || ev.modifiers.meta())
            && !ev.modifiers.alt()
            && !ev.modifiers.shift()
            && ev
                .key
                .as_str()
                .is_some_and(|key| key.eq_ignore_ascii_case("v"))
        {
            ev.prevent_default();
            ev.stop_propagation();
            self.paste();
            true
        } else {
            false
        }
    }
    pub fn launcher(self) -> AnyView {
        AnyView::new(
            view! {Button(icon=IconName::Type,size=ButtonSize::Sm,variant=ButtonVariant::Ghost,
            a11y:expanded=move||self.open.get(),on:click=move |_|self.open.update(|v|*v = !*v)) {{text("mail-rich-title")}}},
        )
    }
    fn disabled(self) -> Signal<bool, LocalStorage> {
        let d = self.draft();
        Signal::derive_local(move || {
            d.loading.get() || d.sending.get() || d.importing.get().is_some()
        })
    }
    fn button(self, label: &'static str, run: impl Fn() + 'static) -> AnyView {
        AnyView::new(
            view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=self.disabled(),on:click=move |_|run()) {{text(label)}}},
        )
    }
    fn icon_button(self, icon: IconName, label: &'static str, run: impl Fn() + 'static) -> AnyView {
        AnyView::new(view! {
            IconButton(
                icon = icon,
                size = ButtonSize::IconSm,
                label = text(label),
                disabled = self.disabled(),
                on:click = move |_| run(),
            )
        })
    }
    pub fn toolbar(self) -> AnyView {
        AnyView::new(move || {
            self.open.get().then(|| AnyView::new(view! {
                column(class = "mail-rich-tools") {
                    row(class = "mail-rich-actions") {
                        {self.icon_button(IconName::Bold, "mail-rich-bold", move || self.mark(Style::Bold))}
                        {self.icon_button(IconName::Italic, "mail-rich-italic", move || self.mark(Style::Italic))}
                        {self.icon_button(IconName::List, "mail-rich-bullets", move || self.mark(Style::Bullets))}
                        {self.icon_button(IconName::ListOrdered, "mail-rich-numbers", move || self.mark(Style::Numbers))}
                        {self.icon_button(IconName::Link, "mail-rich-link", move || self.link())}
                        {self.icon_button(IconName::ClipboardPaste, "mail-rich-paste", move || self.paste())}
                        {self.icon_button(IconName::Image, "mail-rich-image", move || self.choose_image(None))}
                        {self.icon_button(IconName::Eye, "mail-rich-preview", move || self.show_preview())}
                    }
                    {self.image_rows()}
                    {move || (!self.notice.get().is_empty()).then(|| AnyView::new(view! {
                        text(class = "mail-status", a11y:role = zgui::vocab::Role::Status) {{self.notice.get()}}
                    }))}
                }
            }))
        })
    }
    pub fn dialogs(self) -> AnyView {
        let label = zgui_ui_primitives::Binding::from(self.label);
        let url = zgui_ui_primitives::Binding::from(self.url);
        AnyView::new(view! {box{
            ModalDialog(open=self.linking,size=DialogSize::Md){column(class="mail-source-panel"){
                DialogTitle {{text("mail-rich-link")}}
                InputField(label=text("mail-rich-link-label"),placeholder=text("mail-rich-link-label"),value=label)
                InputField(label=text("mail-rich-link-url"),placeholder=text("mail-rich-link-url"),value=url)
                text(class="mail-status") {{move||self.notice.get()}}
                row(class="mail-rich-actions"){
                    Button(size=ButtonSize::Sm,on:click=move |_|self.save_link(false)) {{text("mail-rich-apply")}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.save_link(true)) {{text("mail-rich-unlink")}}
                }
            }}
            {self.preview_dialog()}
        }})
    }
}
