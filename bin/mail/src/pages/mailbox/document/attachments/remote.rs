use super::{FileActions, text};
use crate::{
    features::transport::attachments::{Letter, Part},
    pages::mailbox::{Mailbox, document::files::Source},
};
use gds::ui::{
    IconButtonProps, IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant},
};
use zgui::prelude::*;

pub(in crate::pages::mailbox::document) fn view(mail: Mailbox, epoch: u32, uid: u32) -> AnyView {
    let letter = Letter {
        account: mail.account.get_value(),
        folder: mail.folder.active.get_untracked(),
        epoch,
        uid,
    };
    let entries = RwSignal::new_local(None::<Vec<Part>>);
    let target = StoredValue::new_local(letter);
    AnyView::new(view! {column(class="mail-attachments"){
        Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::FileText,disabled=Signal::derive_local(move ||mail.offline.get()),
            on:click=move |_|{
                let letter=target.get_value();
                mail.files.start(text("mail-transfer-list"),move|control|letter.list(control),move|rows|{
                    entries.try_update(|v|*v=Some(rows));
                });
            }) {{text("mail-transfer-list")}}
        {move||entries.with(|items|items.as_ref().map(|rows|{
            if rows.is_empty(){return AnyView::new(view!{text(class="mail-status") {{text("mail-transfer-no-files")}}});}
            let rows=rows.iter().map(|part|row(target.get_value(),part,mail.files,mail.offline)).collect::<Vec<_>>();
            AnyView::new(view!{scroll(class="mail-transfer-list"){column(class="mail-attachment-list") {{rows}}}})
        }))}
    }})
}

fn row(letter: Letter, part: &Part, files: FileActions, offline: RwSignal<bool>) -> AnyView {
    let filename = part.name.clone();
    let id = part.section.as_str();
    let opening = gds::t_untracked!("mail-open-attachment", name = filename.clone(), part = id);
    let saving = gds::t_untracked!("mail-save-attachment", name = filename.clone(), part = id);
    let details = gds::t_untracked!(
        "mail-transfer-part",
        part = id,
        mime = part.mime.as_str(),
        size = super::super::files::format_bytes(part.wire_bytes)
    );
    let source = StoredValue::new_local(Source::Remote(letter, part.clone()));
    AnyView::new(view! {row(class="mail-attachment-row"){
        column(class="mail-attachment-label"){
            text(class="mail-attachment-name") {{filename}}
            text(class="mail-status") {{details}}
        }
        IconButton(size=ButtonSize::IconSm,icon=IconName::ExternalLink,label=opening,disabled=Signal::derive_local(move ||offline.get()),on:click=move |_|files.open_remote(source.get_value())) {}
        IconButton(size=ButtonSize::IconSm,icon=IconName::Download,label=saving,disabled=Signal::derive_local(move ||offline.get()),on:click=move |_|files.save_source(source.get_value())) {}
    }})
}
