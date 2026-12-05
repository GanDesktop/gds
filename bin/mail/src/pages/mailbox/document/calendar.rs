mod response;
use std::sync::Arc;

use super::{Mailbox, files::FileActions, text};
use crate::{
    entities::{
        calendar::{Event, Invitation, Issue},
        message::Message,
    },
    features::{
        calendar::{Dates, dates_in},
        message_files::Export,
    },
};
use gds::ui::button::{ButtonProps, ButtonSize, ButtonVariant};
use zgui::prelude::*;

fn issue(error: &Issue) -> String {
    match error {
        Issue::UnknownZone(name) => {
            gds::t_untracked!("mail-calendar-unknown", zone = name.as_str())
        }
        Issue::Invalid => text("mail-calendar-invalid"),
        Issue::Limit => text("mail-calendar-limit"),
        Issue::Transfer => text("mail-calendar-transfer"),
    }
}
fn line(value: String) -> AnyView {
    AnyView::new(view! { text(class="mail-calendar-line") {{value}} })
}
fn event(event: &Event) -> AnyView {
    let cancelled = event
        .meeting
        .as_ref()
        .is_some_and(|e| e.method == crate::entities::calendar::scheduling::Method::Cancel);
    let title = if event.summary.is_empty() && cancelled {
        text("mail-meeting-cancellation")
    } else if event.summary.is_empty() {
        text("mail-calendar-untitled")
    } else {
        event.summary.clone()
    };
    let mut lines = match &event.times {
        Ok(p) => match dates_in(p, &chrono::Local) {
            Dates::AllDay(d) => vec![line(gds::t_untracked!("mail-calendar-day", dates = d))],
            Dates::Floating(d) => {
                vec![line(gds::t_untracked!("mail-calendar-floating", dates = d))]
            }
            Dates::Zoned { local, source } => vec![
                line(gds::t_untracked!("mail-calendar-local", dates = local)),
                line(gds::t_untracked!("mail-calendar-source", dates = source)),
            ],
        },
        Err(_) if cancelled => Vec::new(),
        Err(e) => vec![line(issue(e))],
    };
    if !event.location.is_empty() {
        lines.push(line(gds::t_untracked!(
            "mail-calendar-place",
            value = event.location.as_str()
        )));
    }
    if !event.organizer.is_empty() {
        lines.push(line(gds::t_untracked!(
            "mail-calendar-organizer",
            value = event.organizer.as_str()
        )));
    }
    if event.repeats {
        lines.push(line(text("mail-calendar-repeats")));
    }
    AnyView::new(
        view! {column(class="mail-calendar-event"){text(class="mail-calendar-title") {{title}} {lines}}},
    )
}
struct File {
    name: String,
    calendar: Arc<Invitation>,
    declared: Option<String>,
}

impl File {
    fn export(&self) -> Export {
        let name = if self.calendar.encoded {
            format!("{}.encoded", self.name)
        } else if self.name.to_ascii_lowercase().ends_with(".ics") {
            self.name.clone()
        } else {
            format!("{}.ics", self.name)
        };
        Export {
            name,
            bytes: Arc::clone(&self.calendar.bytes),
        }
    }

    fn card(
        &self,
        index: usize,
        page: RwSignal<usize>,
        total: usize,
        mail: Mailbox,
        sender: Option<&str>,
    ) -> AnyView {
        let contents = match self.calendar.events() {
            Ok(events) => event(&events[index]),
            Err(error) => line(issue(error)),
        };
        let files: FileActions = mail.files;
        let response = self
            .calendar
            .events()
            .as_ref()
            .ok()
            .and_then(|events| events.get(index))
            .and_then(|event| event.meeting.as_ref())
            .filter(|e| e.matches_mime(self.declared.as_deref()))
            .map(|e| response::card(mail, e.clone(), sender.map(str::to_owned)));
        let saving = self.export();
        let opening = saving.clone();
        let open = (!self.calendar.encoded).then(|| {
            view! {
                Button(size=ButtonSize::Sm, variant=ButtonVariant::Outline,
                    on:click=move |_|files.open_calendar(opening.clone())) {{text("mail-calendar-open")}}
            }.into_view()
        });
        AnyView::new(view! {
            column(class="mail-calendar") {
                text(class="mail-calendar-caption") {{text("mail-calendar-title")}}
                {contents}
                {response}
                row(class="mail-calendar-tools") {
                    {open}
                    Button(size=ButtonSize::Sm, variant=ButtonVariant::Ghost,
                        on:click=move |_|files.save(saving.clone())) {{text("mail-calendar-save")}}
                    {(total>1).then(||navigation(page,total))}
                }
            }
        })
    }
}

fn navigation(page: RwSignal<usize>, total: usize) -> AnyView {
    AnyView::new(view! {
        row(class="mail-calendar-tools") {
            Button(size=ButtonSize::Sm, variant=ButtonVariant::Ghost,
                disabled=Signal::derive_local(move ||page.get()==0),
                on:click=move |_|page.update(|p|*p=p.saturating_sub(1))) {{text("mail-calendar-previous")}}
            text {{format!("{} / {total}",page.get_untracked()+1)}}
            Button(size=ButtonSize::Sm, variant=ButtonVariant::Ghost,
                disabled=Signal::derive_local(move ||page.get()+1>=total),
                on:click=move |_|page.update(|p|*p=(*p+1).min(total-1))) {{text("mail-calendar-next")}}
        }
    })
}

pub(super) fn view(mail: Mailbox, message: &Message) -> AnyView {
    let files: Vec<File> = message
        .attachments
        .iter()
        .filter_map(|attachment| {
            attachment.invitation.as_ref().map(|calendar| File {
                name: attachment.name.clone(),
                calendar: Arc::clone(calendar),
                declared: attachment.calendar_method.clone(),
            })
        })
        .collect();
    if files.is_empty() {
        return AnyView::new(());
    }
    let sender = (!mail.reader.archived && message.remote_id.is_some())
        .then(|| message.identity.address.clone())
        .flatten();
    let slots = RwSignal::new_local(None);
    let worker = files
        .iter()
        .map(|f| Arc::clone(&f.calendar))
        .collect::<Vec<_>>();
    mail.tasks.run_blocking(
        "Read meeting invitations",
        move || {
            let mut slots = Vec::new();
            for (file, invitation) in worker.iter().enumerate() {
                let count = invitation.events().as_ref().map_or(1, Vec::len);
                slots.extend((0..count).map(|event| (file, event)));
            }
            Ok(slots)
        },
        move |result| {
            slots.try_update(|s| *s = Some(result));
        },
    );
    // A single event stays visible at a time; a long calendar leaves room for the message body.
    let page = RwSignal::new(0usize);
    AnyView::new(move || {
        slots.with(|slots| match slots {
            None => line(text("mail-calendar-loading")),
            Some(Err(_)) => line(text("mail-calendar-invalid")),
            Some(Ok(slots)) => {
                let (file, event) = slots[page.get()];
                files[file].card(event, page, slots.len(), mail, sender.as_deref())
            }
        })
    })
}
