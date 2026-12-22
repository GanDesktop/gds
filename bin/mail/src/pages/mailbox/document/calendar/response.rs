use super::{Mailbox, meta_row, note, text};
use crate::{
    entities::calendar::scheduling::{Meeting, Method},
    features::calendar::rsvp::{self, Action, Prompt},
};
use gds::ui::{
    DescriptionListProps, DescriptionSize,
    button::{ButtonProps, ButtonSize, ButtonVariant},
};
use zgui::prelude::*;

/// Internal default calendar bucket stored alongside RFC 6047 RSVP state; actual calendar
/// management lives in the user's standalone Calendar app via `text/calendar` MIME handoff.
const DEFAULT_RSVP_BUCKET: &str = "Personal";

pub(super) fn section(
    mail: Mailbox,
    event: Meeting,
    sender: Option<String>,
    export_actions: impl Fn() -> AnyView + 'static,
) -> AnyView {
    let Some(sender) = sender else {
        return AnyView::new(view! {
            column(class = "mail-calendar-meta") {
                {note(text("mail-meeting-account"))}
                row(class = "mail-calendar-footer") { {export_actions()} }
            }
        });
    };
    if !event.organizer.eq_ignore_ascii_case(&sender) {
        return AnyView::new(view! {
            column(class = "mail-calendar-meta") {
                {note(text("mail-meeting-origin"))}
                row(class = "mail-calendar-footer") { {export_actions()} }
            }
        });
    }
    let account = mail.account.get_value();
    let initial = RwSignal::new_local(None::<Result<Option<Prompt>, String>>);
    mail.tasks.run_blocking(
        "Read invited attendee identity",
        move || rsvp::prompt(&account, event, Some(&sender)),
        move |r| {
            initial.try_update(|p| *p = Some(r.map_err(|e| e.to_string())));
        },
    );
    AnyView::new(move || match initial.get() {
        None => AnyView::new(view! {
            row(class = "mail-calendar-footer") {
                {note(text("mail-calendar-loading"))}
                {export_actions()}
            }
        }),
        Some(Err(reason)) => AnyView::new(view! {
            column(class = "mail-calendar-meta") {
                {note(reason)}
                row(class = "mail-calendar-footer") { {export_actions()} }
            }
        }),
        Some(Ok(None)) => AnyView::new(view! {
            column(class = "mail-calendar-meta") {
                {note(text("mail-meeting-not-invited"))}
                row(class = "mail-calendar-footer") { {export_actions()} }
            }
        }),
        Some(Ok(Some(prompt))) => controls(mail, prompt, export_actions()),
    })
}

fn controls(mail: Mailbox, prompt: Prompt, export_actions: AnyView) -> AnyView {
    let saved = RwSignal::new_local(prompt.saved.clone());
    let identity = RwSignal::new(
        prompt
            .saved
            .as_ref()
            .map(|r| r.attendee.clone())
            .unwrap_or_else(|| {
                if prompt.identities.len() == 1 {
                    prompt.identities[0].clone()
                } else {
                    String::new()
                }
            }),
    );
    let identities = prompt.identities.clone();
    let kind = prompt.event.method;
    let stale = prompt.saved.as_ref().is_some_and(|s| {
        (s.event.sequence, s.event.stamp) > (prompt.event.sequence, prompt.event.stamp)
    });
    let prompt = StoredValue::new_local(prompt);
    let busy = RwSignal::new(false);
    let notice = RwSignal::new(String::new());
    let go = move |choice: Option<Action>| {
        if busy.get_untracked() {
            return;
        }
        let a = mail.account.get_value();
        let offline = mail.offline.get_untracked();
        let p = prompt.get_value();
        let id = identity.get_untracked();
        let bucket = saved
            .with_untracked(|s| s.as_ref().map(|r| r.target.clone()))
            .unwrap_or_else(|| DEFAULT_RSVP_BUCKET.to_owned());
        busy.set(true);
        notice.set(String::new());
        mail.tasks.run_blocking(
            "Send meeting response",
            move || match choice {
                Some(c) => p.choose(&a, Some(&id), &bucket, c, offline),
                None => p.retry(&a, offline),
            },
            move |r| {
                if busy.try_get_untracked().is_none() {
                    return;
                }
                busy.set(false);
                match r {
                    Ok(r) => saved.set(Some(r)),
                    Err(e) => notice.set(e.to_string()),
                }
            },
        );
    };

    let attendee_row = if identities.len() == 1 {
        let addr = identities[0].clone();
        meta_row(
            "mail-calendar-label-attendee",
            AnyView::new(view! { text(class = "mail-calendar-value") {{addr}} }),
        )
    } else {
        let chips = identities
            .into_iter()
            .map(|addr| {
                let label = addr.clone();
                let active = addr.clone();
                view! {
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Outline,
                        toggled = Signal::derive_local(move || active == identity.get()),
                        on:click = move |_| identity.set(addr.clone()),
                    ) {{label}}
                }
                .into_view()
            })
            .collect::<Vec<_>>();
        meta_row(
            "mail-calendar-label-attendee",
            AnyView::new(view! { row(class = "mail-calendar-identities") {{chips}} }),
        )
    };

    let rsvp_button = move |action: Action, label: &'static str, primary: bool| {
        let is_active = Signal::derive_local(move || {
            saved.with(|s| {
                s.as_ref().is_some_and(|r| {
                    r.response == action.response()
                        && prompt.with_value(|p| {
                            r.event.sequence == p.event.sequence && r.event.stamp == p.event.stamp
                        })
                })
            })
        });
        let variant = if primary {
            ButtonVariant::Default
        } else {
            ButtonVariant::Outline
        };
        AnyView::new(view! {
            Button(
                size = ButtonSize::Sm,
                variant = variant,
                toggled = is_active,
                disabled = Signal::derive_local(move || {
                    busy.get() || identity.get().is_empty() || is_active.get()
                }),
                on:click = move |_| go(Some(action)),
            ) {{text(label)}}
        })
    };

    let status_row = move || {
        saved.with(|s| {
            s.as_ref().map(|r| {
                let response = text(&format!("mail-meeting-state-{}", r.response));
                let delivery = r
                    .delivery
                    .as_deref()
                    .map(|d| text(&format!("mail-queue-{d}")))
                    .unwrap_or_else(|| text("mail-meeting-no-reply"));
                let summary = gds::t_untracked!(
                    "mail-meeting-record",
                    response = response,
                    delivery = delivery
                );
                meta_row(
                    "mail-calendar-label-status",
                    AnyView::new(view! { text(class = "mail-calendar-value") {{summary}} }),
                )
            })
        })
    };

    let footer_left = if kind == Method::Cancel {
        AnyView::new(view! { {note(text("mail-meeting-cancel-info"))} })
    } else if stale {
        AnyView::new(view! { {note(text("mail-meeting-stale"))} })
    } else {
        AnyView::new(view! {
            row(class = "mail-calendar-rsvp") {
                {rsvp_button(Action::Accept, "mail-meeting-accept", true)}
                {rsvp_button(Action::Tentative, "mail-meeting-tentative", false)}
                {rsvp_button(Action::Decline, "mail-meeting-decline", false)}
                {move || saved.with(|s| {
                    s.as_ref()
                        .and_then(|r| r.delivery.as_deref())
                        .is_some_and(|d| matches!(d, "queued" | "deferred" | "rejected"))
                }).then(|| view! {
                    Button(
                        size = ButtonSize::Sm,
                        variant = ButtonVariant::Outline,
                        disabled = Signal::derive_local(move || busy.get() || mail.offline.get()),
                        on:click = move |_| go(None),
                    ) {{text("mail-meeting-retry")}}
                }.into_view())}
            }
        })
    };

    AnyView::new(view! {
        column(class = "mail-calendar-meta") {
            DescriptionList(size = DescriptionSize::Sm) {
                {attendee_row}
                {status_row}
            }
            {move || (!notice.get().is_empty()).then(|| note(notice.get()))}
            row(class = "mail-calendar-footer") {
                {footer_left}
                {export_actions}
            }
        }
    })
}
