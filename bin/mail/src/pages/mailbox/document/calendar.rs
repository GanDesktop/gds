mod response;
use std::sync::Arc;

use super::{Mailbox, files::FileActions, text};
use crate::{
    entities::{
        calendar::{Event, Invitation, Issue, scheduling::Method},
        message::Message,
    },
    features::{
        calendar::{Dates, dates_in},
        message_files::Export,
    },
};
use gds::ui::{
    DescriptionListProps, DescriptionRowProps, DescriptionSize, IconName, IconProps, TagProps,
    TagSize,
    button::{ButtonProps, ButtonSize, ButtonVariant},
};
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

pub(super) fn note(value: String) -> AnyView {
    AnyView::new(view! { text(class = "mail-calendar-note") {{value}} })
}

pub(super) fn meta_row(label: &'static str, value: AnyView) -> AnyView {
    AnyView::new(view! {
        DescriptionRow(label = text(label)) {
            {value}
        }
    })
}

fn split_datetime_offset(part: &str) -> Option<(&str, &str, &str)> {
    let mut parts = part.split_whitespace();
    let date = parts.next()?;
    let time = parts.next()?;
    let offset = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    Some((date, time, offset))
}

/// Collapse redundant same-day dates and repeated UTC offsets in local ranges
/// (`2026-12-14 10:00 +08:00 → 2026-12-14 11:00 +08:00` -> `2026-12-14  10:00 – 11:00 (+08:00)`).
fn format_local_range(raw: &str) -> String {
    let Some((start, end)) = raw.split_once(" → ") else {
        return split_datetime_offset(raw)
            .map_or_else(|| raw.to_owned(), |(d, t, off)| format!("{d}  {t} ({off})"));
    };
    let (Some((d1, t1, o1)), Some((d2, t2, o2))) =
        (split_datetime_offset(start), split_datetime_offset(end))
    else {
        return raw.to_owned();
    };
    if d1 == d2 && o1 == o2 {
        format!("{d1}  {t1} – {t2} ({o1})")
    } else if o1 == o2 {
        format!("{d1} {t1} → {d2} {t2} ({o1})")
    } else {
        format!("{d1} {t1} ({o1}) → {d2} {t2} ({o2})")
    }
}

/// Format the sender's original timezone string concisely and omit it when identical to local time.
fn format_source_hint(local_raw: &str, source_raw: &str) -> Option<String> {
    let (tz, rest) = source_raw.split_once(' ')?;
    if rest == local_raw {
        return None;
    }
    let formatted = if let Some((start, end)) = rest.split_once(" → ") {
        match (split_datetime_offset(start), split_datetime_offset(end)) {
            (Some((d1, t1, o1)), Some((d2, t2, o2))) if d1 == d2 && o1 == o2 => {
                let local_date = local_raw.split_whitespace().next();
                if local_date == Some(d1) {
                    format!("{tz} {t1} – {t2} ({o1})")
                } else {
                    format!("{tz} {d1} {t1} – {t2} ({o1})")
                }
            }
            (Some((d1, t1, o1)), Some((d2, t2, o2))) if o1 == o2 => {
                format!("{tz} {d1} {t1} → {d2} {t2} ({o1})")
            }
            _ => source_raw.to_owned(),
        }
    } else {
        source_raw.to_owned()
    };
    Some(gds::t_untracked!(
        "mail-calendar-source-hint",
        dates = formatted.as_str()
    ))
}

fn event_details(event: &Event, cancelled: bool) -> AnyView {
    let mut rows = Vec::new();
    match &event.times {
        Ok(p) => match dates_in(p, &chrono::Local) {
            Dates::AllDay(d) => rows.push(meta_row(
                "mail-calendar-label-time",
                AnyView::new(view! {
                    text(class = "mail-calendar-value") {{gds::t_untracked!("mail-calendar-day", dates = d)}}
                }),
            )),
            Dates::Floating(d) => rows.push(meta_row(
                "mail-calendar-label-time",
                AnyView::new(view! {
                    column(class = "mail-calendar-value-stack") {
                        text(class = "mail-calendar-value") {{d}}
                        text(class = "mail-calendar-sub") {{text("mail-calendar-floating-hint")}}
                    }
                }),
            )),
            Dates::Zoned { local, source } => {
                let primary = format_local_range(&local);
                let secondary = format_source_hint(&local, &source);
                rows.push(meta_row(
                    "mail-calendar-label-time",
                    AnyView::new(view! {
                        column(class = "mail-calendar-value-stack") {
                            text(class = "mail-calendar-value") {{primary}}
                            {secondary.map(|hint| view! { text(class = "mail-calendar-sub") {{hint}} }.into_view())}
                        }
                    }),
                ));
            }
        },
        Err(_) if cancelled => {}
        Err(e) => rows.push(note(issue(e))),
    }
    if !event.location.is_empty() {
        let place = event.location.clone();
        rows.push(meta_row(
            "mail-calendar-label-place",
            AnyView::new(view! { text(class = "mail-calendar-value") {{place}} }),
        ));
    }
    if !event.organizer.is_empty() {
        let org = event.organizer.clone();
        rows.push(meta_row(
            "mail-calendar-label-organizer",
            AnyView::new(view! { text(class = "mail-calendar-value") {{org}} }),
        ));
    }
    AnyView::new(view! {
        DescriptionList(size = DescriptionSize::Sm, class = "mail-calendar-meta") {{rows}}
    })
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

    fn export_actions(&self, files: FileActions) -> AnyView {
        let saving = self.export();
        let opening = saving.clone();
        let open = (!self.calendar.encoded).then(|| {
            view! {
                Button(
                    size = ButtonSize::Sm,
                    variant = ButtonVariant::Outline,
                    icon = IconName::Calendar,
                    on:click = move |_| files.open_calendar(opening.clone()),
                ) {{text("mail-calendar-open")}}
            }
            .into_view()
        });
        AnyView::new(view! {
            row(class = "mail-calendar-export") {
                {open}
                Button(
                    size = ButtonSize::Sm,
                    variant = ButtonVariant::Ghost,
                    on:click = move |_| files.save(saving.clone()),
                ) {{text("mail-calendar-save")}}
            }
        })
    }

    fn card(
        &self,
        index: usize,
        page: RwSignal<usize>,
        total: usize,
        mail: Mailbox,
        sender: Option<&str>,
    ) -> AnyView {
        let files: FileActions = mail.files;
        let export_for_section = self.export_actions(files);
        let (cancelled, title, repeats, details, meeting) = match self.calendar.events() {
            Ok(events) => {
                let ev = &events[index];
                let cancelled = ev
                    .meeting
                    .as_ref()
                    .is_some_and(|m| m.method == Method::Cancel);
                let title = if ev.summary.is_empty() && cancelled {
                    text("mail-meeting-cancellation")
                } else if ev.summary.is_empty() {
                    text("mail-calendar-untitled")
                } else {
                    ev.summary.clone()
                };
                let meeting = ev
                    .meeting
                    .as_ref()
                    .filter(|m| m.matches_mime(self.declared.as_deref()))
                    .cloned();
                (
                    cancelled,
                    title,
                    ev.repeats,
                    event_details(ev, cancelled),
                    meeting,
                )
            }
            Err(error) => (
                false,
                text("mail-calendar-title"),
                false,
                note(issue(error)),
                None,
            ),
        };
        let eyebrow = if cancelled {
            text("mail-meeting-cancellation")
        } else {
            text("mail-calendar-title")
        };
        let lower = match meeting {
            Some(meeting) => {
                let export_builder = {
                    let saving = self.export();
                    let encoded = self.calendar.encoded;
                    move || {
                        let opening = saving.clone();
                        let saving_click = saving.clone();
                        let open = (!encoded).then(|| {
                            view! {
                                Button(
                                    size = ButtonSize::Sm,
                                    variant = ButtonVariant::Outline,
                                    icon = IconName::Calendar,
                                    on:click = move |_| files.open_calendar(opening.clone()),
                                ) {{text("mail-calendar-open")}}
                            }
                            .into_view()
                        });
                        AnyView::new(view! {
                            row(class = "mail-calendar-export") {
                                {open}
                                Button(
                                    size = ButtonSize::Sm,
                                    variant = ButtonVariant::Ghost,
                                    on:click = move |_| files.save(saving_click.clone()),
                                ) {{text("mail-calendar-save")}}
                            }
                        })
                    }
                };
                response::section(mail, meeting, sender.map(str::to_owned), export_builder)
            }
            None => AnyView::new(view! {
                row(class = "mail-calendar-footer") {
                    {export_for_section}
                }
            }),
        };
        AnyView::new(view! {
            column(
                class = "mail-calendar",
                class:mail-calendar-cancelled = cancelled,
                a11y:role = Role::Region,
                a11y:label = eyebrow.clone(),
            ) {
                row(class = "mail-calendar-header") {
                    column(class = "mail-calendar-heading") {
                        row(class = "mail-calendar-eyebrow") {
                            Icon(
                                name = IconName::Calendar,
                                size = 14.0,
                                class = "mail-calendar-eyebrow-icon",
                            )
                            text(class = "mail-calendar-caption") {{eyebrow}}
                            {repeats.then(|| view! {
                                Tag(pill = true, size = TagSize::Xs, outline = true) {{text("mail-calendar-repeats")}}
                            }.into_view())}
                        }
                        text(class = "mail-calendar-title") {{title}}
                    }
                    {(total > 1).then(|| navigation(page, total))}
                }
                {details}
                {lower}
            }
        })
    }
}

fn navigation(page: RwSignal<usize>, total: usize) -> AnyView {
    AnyView::new(view! {
        row(class = "mail-calendar-pager") {
            Button(
                size = ButtonSize::Sm,
                variant = ButtonVariant::Ghost,
                disabled = Signal::derive_local(move || page.get() == 0),
                on:click = move |_| page.update(|p| *p = p.saturating_sub(1)),
            ) {{text("mail-calendar-previous")}}
            text(class = "mail-calendar-pager-count") {{format!("{} / {total}", page.get_untracked() + 1)}}
            Button(
                size = ButtonSize::Sm,
                variant = ButtonVariant::Ghost,
                disabled = Signal::derive_local(move || page.get() + 1 >= total),
                on:click = move |_| page.update(|p| *p = (*p + 1).min(total - 1)),
            ) {{text("mail-calendar-next")}}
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
            None => AnyView::new(view! {
                column(class = "mail-calendar") {
                    {note(text("mail-calendar-loading"))}
                }
            }),
            Some(Err(_)) => AnyView::new(view! {
                column(class = "mail-calendar") {
                    {note(text("mail-calendar-invalid"))}
                }
            }),
            Some(Ok(slots)) => {
                let (file, event) = slots[page.get()];
                files[file].card(event, page, slots.len(), mail, sender.as_deref())
            }
        })
    })
}
