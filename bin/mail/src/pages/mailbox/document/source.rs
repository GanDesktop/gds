use std::sync::Arc;

use gds::{
    i18n::text_untracked as text,
    ui::{
        CopyButtonProps, IconButtonProps, IconName, SegmentedControlProps, SegmentedOption,
        SegmentedSize,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
        field::TextareaFieldProps,
    },
};
use zgui::{prelude::*, reactive::UnsyncCallback};

use crate::{entities::message::safe_name, features::message_files::Export};

use super::files::FileActions;

const PAGE_BYTES: usize = 8192;

#[derive(Clone)]
pub(super) struct Source {
    raw: Arc<[u8]>,
    headers: usize,
    name: String,
    open: RwSignal<bool, LocalStorage>,
    full: RwSignal<bool>,
    page: RwSignal<usize>,
}

impl Source {
    pub(super) fn new(raw: Arc<[u8]>, headers: usize, subject: &str) -> Self {
        Self {
            raw,
            headers,
            name: format!("{}.eml", safe_name(subject, "message")),
            open: RwSignal::new_local(false),
            full: RwSignal::new(false),
            page: RwSignal::new(0),
        }
    }

    pub(super) fn show(&self) {
        self.page.set(0);
        self.full.set(false);
        self.open.set(true);
    }

    pub(super) fn export(&self) -> Export {
        Export {
            name: self.name.clone(),
            bytes: Arc::clone(&self.raw),
        }
    }

    pub(super) fn view(self, files: FileActions, status: RwSignal<String>) -> AnyView {
        let open = self.open;
        let full = self.full;
        let page = self.page;
        let header_len = self.headers;
        let raw_len = self.raw.len();
        let raw = StoredValue::new_local(Arc::clone(&self.raw));
        let file = StoredValue::new_local(self.export());
        let page_count = move || {
            if full.get() { raw_len } else { header_len }
                .div_ceil(PAGE_BYTES)
                .max(1)
        };
        let view_options = Signal::stored_local(vec![
            SegmentedOption::new("headers", text("mail-full-headers")),
            SegmentedOption::new("raw", text("mail-raw-mime")),
        ]);
        let view_value =
            Signal::derive_local(move || if full.get() { "raw" } else { "headers" }.to_owned());
        let headers_copy =
            Signal::derive_local(move || raw.with_value(|bytes| printable(&bytes[..header_len])));
        AnyView::new(view! {
            ModalDialog(open = open, size = DialogSize::Lg, class = "mail-source-dialog") {
                column(class = "mail-source-panel") {
                    DialogTitle {{text("mail-inspect-source")}}
                    row(class = "mail-source-tools") {
                        SegmentedControl(
                            options = view_options,
                            value = view_value,
                            size = SegmentedSize::Sm,
                            on_change = UnsyncCallback::new(move |next: String| {
                                page.set(0);
                                full.set(next == "raw");
                            }),
                        )
                    }
                    for slice in move || [(full.get(), page.get())], key = |p: &(bool, usize)| *p {
                        {{
                            let content = raw.with_value(|raw| {
                                let bytes = if slice.0 { &raw[..] } else { &raw[..header_len] };
                                printable(&bytes[edge(bytes, slice.1 * PAGE_BYTES)..edge(bytes, (slice.1 + 1) * PAGE_BYTES)])
                            });
                            view! { TextareaField(class = "mail-source-text", read_only = true, default_value = Some(content),
                                label = text(if slice.0 { "mail-raw-mime" } else { "mail-full-headers" })) }
                        }}
                    }
                    row(class = "mail-source-tools") {
                        {move || (page_count() > 1).then(|| view! {
                            row(class = "mail-source-tools") {
                                IconButton(size = ButtonSize::IconSm, icon = IconName::ArrowLeft, label = text("mail-source-previous"),
                                    disabled = Signal::derive_local(move || page.get() == 0), on:click = move |_| page.update(|p| *p = p.saturating_sub(1))) {}
                                text(class = "mail-page-counter") {{move || format!("{} / {}", page.get() + 1, page_count())}}
                                IconButton(size = ButtonSize::IconSm, icon = IconName::ArrowRight, label = text("mail-source-next"),
                                    disabled = Signal::derive_local(move || page.get() + 1 >= page_count()),
                                    on:click = move |_| { if page.get_untracked() + 1 < page_count() {page.update(|p| *p += 1);} }) {}
                            }
                        })}
                        CopyButton(
                            value = headers_copy,
                            label = text("mail-copy-headers"),
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Sm,
                            on_copied = UnsyncCallback::new(move |_| status.set(text("mail-copied"))),
                            on_error = UnsyncCallback::new(move |()| status.set(text("mail-clipboard-error"))),
                        )
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline,
                            on:click = move |_| { open.set(false); files.save(file.get_value()); }) {{text("mail-save-eml")}}
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
                            on:click = move |_| open.set(false)) {{text("mail-close")}}
                    }
                }
            }
        })
    }
}

fn edge(bytes: &[u8], limit: usize) -> usize {
    if limit == 0 {
        return 0;
    }
    let mut index = limit.min(bytes.len());
    // Carry only possible UTF-8 continuations into the preceding page.
    while index < bytes.len() && index.saturating_sub(limit) < 3 && (bytes[index] & 0xc0) == 0x80 {
        index += 1;
    }
    index
}

fn printable(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for chunk in bytes.utf8_chunks() {
        for ch in chunk.valid().chars() {
            if ch.is_control() && !matches!(ch, '\n' | '\r' | '\t') {
                let _ = write!(result, "\\x{:02X}", ch as u32);
            } else {
                result.push(ch);
            }
        }
        for byte in chunk.invalid() {
            let _ = write!(result, "\\x{byte:02X}");
        }
    }
    result
}

#[cfg(test)]
mod tests;
