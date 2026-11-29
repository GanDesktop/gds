use super::files::FileActions;
use crate::{entities::message::ReceivedAttachment, features::message_files::Export};
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName,
        button::{ButtonProps, ButtonSize, ButtonVariant},
    },
};
use zgui::prelude::*;

pub(super) fn list(attachments: &[ReceivedAttachment], files: FileActions) -> AnyView {
    if attachments.is_empty() {
        return AnyView::new(());
    }
    let expanded = RwSignal::new(false);
    let entries = StoredValue::new_local(attachments.to_vec());
    let label = gds::t!("mail-attachments", count = attachments.len() as i64);
    AnyView::new(view! {
        column(class = "mail-attachments") {
            Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost, icon = IconName::FileText,
                class = "mail-attachment-toggle", a11y:expanded = move || expanded.get(),
                on:click = move |_| expanded.update(|v| *v = !*v)) {{label}}
            {move || expanded.get().then(|| {
                let rows = entries.with_value(|entries| entries.iter().map(|item| row(item, files)).collect::<Vec<_>>());
                view! { column(class = "mail-attachment-list") {{rows}} }
            })}
        }
    })
}

fn row(item: &ReceivedAttachment, files: FileActions) -> AnyView {
    let name = item.name.clone();
    let size = item
        .bytes
        .as_ref()
        .map(|b| gds::t!("mail-file-bytes", count = b.len() as i64))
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
    let info = format!("{} · {} · {} · {}", item.part, kind, item.mime, size);
    let payload = item.bytes.as_ref().ok().map(|bytes| Export {
        name: name.clone(),
        bytes: bytes.clone(),
    });
    let available = payload.is_some();
    let file = StoredValue::new_local(payload);
    AnyView::new(view! {
        row(class = "mail-attachment-row") {
            column(class = "mail-attachment-label") {
                text(class = "mail-attachment-name") {{name}}
                text(class = "mail-status") {{info}}
            }
            IconButton(icon = IconName::ExternalLink, label = open_label, disabled = !available,
                on:click = move |_| { if let Some(value) = file.get_value() { files.open_attachment(value); } }) {}
            IconButton(icon = IconName::Download, label = save_label, disabled = !available,
                on:click = move |_| { if let Some(value) = file.get_value() { files.save(value); } }) {}
        }
    })
}
