use super::{FileActions, Preview, ReceivedAttachment, text};
use crate::{
    entities::message::tnef::{Contents, Envelope},
    features::message_files::Export,
};
use gds::ui::{
    IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant},
};
use std::sync::Arc;
use zgui::prelude::*;

fn line(value: String) -> AnyView {
    AnyView::new(view! {text(class="mail-calendar-line") {{value}}})
}

fn contents(
    data: &Contents,
    part: &str,
    files: FileActions,
    preview: Preview,
    nesting: u8,
) -> AnyView {
    let mut rows = Vec::new();
    let file = |id: String, name: String, mime: String, bytes: Arc<[u8]>| {
        super::row(
            &ReceivedAttachment {
                tnef: None,
                invitation: None,
                calendar_method: None,
                part: id,
                name,
                mime,
                inline: false,
                bytes: Ok(bytes),
            },
            files,
            preview,
            nesting,
        )
    };
    if data.meeting.present() {
        let m = &data.meeting;
        rows.push(line(gds::t_untracked!(
            "mail-tnef-meeting",
            class = m.class.as_str()
        )));
        if !m.subject.is_empty() {
            rows.push(line(m.subject.clone()));
        }
        for (time, start) in [(m.start, true), (m.end, false)] {
            if let Some(t) = time {
                let when = t.format("%Y-%m-%d %H:%M UTC").to_string();
                rows.push(line(if start {
                    gds::t_untracked!("mail-tnef-start", when = when)
                } else {
                    gds::t_untracked!("mail-tnef-end", when = when)
                }));
            }
        }
        if !m.location.is_empty() {
            rows.push(line(gds::t_untracked!(
                "mail-calendar-place",
                value = m.location.as_str()
            )));
        }
    }
    if let Some(rtf) = &data.rtf {
        rows.push(line(text("mail-tnef-rich")));
        rows.push(file(
            format!("{part}/rtf"),
            "message.rtf".into(),
            "application/rtf".into(),
            Arc::clone(rtf),
        ));
    }
    if !data.files.is_empty() {
        rows.push(line(text("mail-tnef-files")));
        for (i, f) in data.files.iter().enumerate() {
            rows.push(file(
                format!("{part}/{}", i + 1),
                f.name.clone(),
                f.mime.clone(),
                Arc::clone(&f.bytes),
            ));
        }
    }
    if !data.plain.is_empty() {
        rows.push(line(text("mail-tnef-text")));
        rows.push(line(data.plain.clone()));
    }
    if data.partial {
        rows.push(line(text("mail-tnef-partial")));
    }
    if rows.is_empty() {
        rows.push(line(text("mail-tnef-empty")));
    }
    AnyView::new(
        view! {scroll(class="mail-transfer-list"){column(class="mail-tnef-entries") {{rows}}}},
    )
}

pub(super) fn view(
    item: &ReceivedAttachment,
    envelope: Arc<Envelope>,
    files: FileActions,
    preview: Preview,
    nesting: u8,
    plain: bool,
) -> AnyView {
    let expanded = RwSignal::new(false);
    let loaded = RwSignal::new_local(None::<Option<Arc<Contents>>>);
    let busy = RwSignal::new(false);
    let original = Export {
        name: if envelope.encoded {
            format!("{}.encoded", item.name)
        } else {
            item.name.clone()
        },
        bytes: Arc::clone(&envelope.bytes),
    };
    let save = text(if envelope.encoded {
        "mail-tnef-encoded"
    } else {
        "mail-tnef-original"
    });
    let title = gds::t_untracked!("mail-tnef-show", name = item.name.as_str());
    let part = item.part.clone();
    AnyView::new(view! {column(class="mail-attachments") {
        row(class="mail-calendar-tools"){
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::FileText,a11y:expanded=move||expanded.get(),on:click=move |_|{
                expanded.update(|v|*v = !*v);
                if !expanded.get_untracked() || busy.get_untracked() || loaded.with_untracked(Option::is_some) {return;}
                busy.set(true);
                let package=Arc::clone(&envelope);
                let scope = gds::app::Gds::current().tasks().owner_scope("Outlook attachment");
                files.run("Unpack Outlook attachment",async move {Ok(scope.spawn_blocking_named("Inspect Outlook attachment", move||package.inspect()).await?)},move|result|{
                    loaded.try_update(|state|*state=Some(result));
                    busy.try_update(|v|*v=false);
                });
            }) {{title}}
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::Download,on:click=move |_|files.save(original.clone())) {{save}}
        }
        {move||expanded.get().then(||{
            let info=loaded.with(|s|match s{
                None=>line(text("mail-tnef-loading")),
                Some(None)=>line(text("mail-tnef-invalid")),
                Some(Some(data))=>contents(data,&part,files,preview,nesting),
            });
            AnyView::new(view! {column(class="mail-tnef-contents") {
                {plain.then(||line(text("mail-tnef-plain")))}
                {info}
            }})
        })}
    }})
}
