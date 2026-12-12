pub(super) mod remote;
mod tnef;
use super::{files::FileActions, preview::Preview};
use crate::features::attachment_preview;
use crate::{entities::message::ReceivedAttachment, features::message_files::Export};
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName,
        button::{ButtonProps, ButtonSize, ButtonVariant},
    },
};
use zgui::prelude::*;

pub(super) fn list(
    message: &crate::entities::message::Message,
    files: FileActions,
    preview: Preview,
) -> AnyView {
    let nesting = message.nesting;
    let packages = message
        .attachments
        .iter()
        .filter_map(|item| {
            item.tnef.as_ref().map(|envelope| {
                tnef::view(
                    item,
                    envelope.clone(),
                    files,
                    preview,
                    nesting,
                    message.has_plain_part,
                )
            })
        })
        .collect::<Vec<_>>();
    let attachments = message
        .attachments
        .iter()
        .filter(|item| item.tnef.is_none())
        .cloned()
        .collect::<Vec<_>>();
    if attachments.is_empty() && packages.is_empty() {
        return AnyView::new(());
    }
    if attachments.is_empty() {
        return AnyView::new(view! {column {{packages}}});
    }
    let only_files = !message.has_plain_part && message.html.is_none();
    let expanded = RwSignal::new(only_files || attachments.len() <= 3);
    let label = gds::t!("mail-attachments", count = attachments.len() as i64);
    let entries = StoredValue::new_local(attachments);
    AnyView::new(view! {
        column(class = "mail-attachments") {
            {packages}
            Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost, icon = IconName::Paperclip,
                class = "mail-attachment-toggle", a11y:expanded = move || expanded.get(),
                on:click = move |_| expanded.update(|v| *v = !*v)) {{label}}
            {move || expanded.get().then(|| {
                let rows = entries.with_value(|entries| entries.iter().map(|item| row(item, files, preview, nesting)).collect::<Vec<_>>());
                view! { row(class = "mail-attachment-chips") {{rows}} }
            })}
        }
    })
}

fn row(item: &ReceivedAttachment, files: FileActions, preview: Preview, nesting: u8) -> AnyView {
    let name = item.name.clone();
    let size = item
        .bytes
        .as_ref()
        .map(|b| super::files::format_bytes(b.len() as u64))
        .unwrap_or_else(|_| text("mail-file-invalid"));
    let kind = if item.inline {
        text("mail-inline-file")
    } else {
        text("mail-attached-file")
    };
    let open_label = gds::t!(
        "mail-open-attachment",
        name = name.clone(),
        part = item.part.clone()
    );
    let save_label = gds::t!(
        "mail-save-attachment",
        name = name.clone(),
        part = item.part.clone()
    );
    let actual = item
        .bytes
        .as_ref()
        .ok()
        .and_then(|b| attachment_preview::detected(b));
    let media_type = actual
        .filter(|mime| *mime != item.mime)
        .map(|mime| {
            gds::t!(
                "mail-detected-type",
                declared = item.mime.clone(),
                actual = mime.to_owned()
            )
        })
        .unwrap_or_else(|| item.mime.clone());
    let info = format!("{} · {} · {} · {}", item.part, kind, media_type, size);
    let payload = item.bytes.as_ref().ok().map(|bytes| Export {
        name: name.clone(),
        bytes: bytes.clone(),
    });
    let kind = item
        .bytes
        .as_ref()
        .ok()
        .and_then(|b| attachment_preview::kind(&item.mime, b));
    let preview_label = gds::t!(
        "mail-preview-attachment",
        name = name.clone(),
        part = item.part.clone()
    );
    let available = payload.is_some();
    let file = StoredValue::new_local(payload);
    AnyView::new(view! {
        row(class = "mail-attachment-row") {
            column(class = "mail-attachment-label") {
                text(class = "mail-attachment-name") {{name}}
                text(class = "mail-status") {{info}}
            }
            {kind.map(|kind| view! {
                IconButton(size = ButtonSize::IconSm, icon = IconName::Eye, label=preview_label, on:click=move |_| {
                    if let Some(value)=file.get_value() {preview.show(value,kind,nesting);}
                }) {}
            }.into_view())}
            IconButton(size = ButtonSize::IconSm, icon = IconName::ExternalLink, label = open_label, disabled = !available,
                on:click = move |_| { if let Some(value) = file.get_value() { files.open_attachment(value); } }) {}
            IconButton(size = ButtonSize::IconSm, icon = IconName::Download, label = save_label, disabled = !available,
                on:click = move |_| { if let Some(value) = file.get_value() { files.save(value); } }) {}
        }
    })
}
