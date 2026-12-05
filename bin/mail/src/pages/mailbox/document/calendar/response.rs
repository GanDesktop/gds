use super::{Mailbox, line, text};
use crate::{
    entities::calendar::scheduling::{Meeting, Method},
    features::calendar::rsvp::{self, Action, Prompt},
};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::InputFieldProps,
};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

pub(super) fn card(mail: Mailbox, event: Meeting, sender: Option<String>) -> AnyView {
    let Some(sender) = sender else {
        return line(text("mail-meeting-account"));
    };
    if !event.organizer.eq_ignore_ascii_case(&sender) {
        return line(text("mail-meeting-origin"));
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
        None => line(text("mail-calendar-loading")),
        Some(Err(reason)) => line(reason),
        Some(Ok(None)) => line(text("mail-meeting-not-invited")),
        Some(Ok(Some(p))) => controls(mail, p),
    })
}
fn controls(mail: Mailbox, prompt: Prompt) -> AnyView {
    let saved = RwSignal::new_local(prompt.saved.clone());
    let target = RwSignal::new(
        prompt
            .saved
            .as_ref()
            .map(|r| r.target.clone())
            .unwrap_or_else(|| text("mail-meeting-personal")),
    );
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
    let dest = prompt.event.organizer.clone();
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
        let name = target.get_untracked();
        busy.set(true);
        notice.set(String::new());
        mail.tasks.run_blocking(
            "Update local calendar and meeting response",
            move || match choice {
                Some(c) => p.choose(&a, Some(&id), &name, c, offline),
                None => p.retry(&a, offline),
            },
            move |r| {
                if busy.try_get_untracked().is_none() {
                    return;
                }
                busy.set(false);
                match r {
                    Ok(r) => {
                        saved.set(Some(r));
                    }
                    Err(e) => notice.set(e.to_string()),
                }
            },
        );
    };
    let field = Binding::controlled(Signal::derive_local(move || target.get()), move |s| {
        target.set(s)
    });
    let button = move |action: Action, label: &'static str| {
        AnyView::new(view! {
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||busy.get()||identity.get().is_empty()||target.get().trim().is_empty()||saved.with(|s|s.as_ref().is_some_and(|r|r.response==action.response()&&prompt.with_value(|p|r.event.sequence==p.event.sequence&&r.event.stamp==p.event.stamp)))),on:click=move |_|go(Some(action))) {{text(label)}}
        })
    };
    let who = if identities.len() == 1 {
        line(gds::t_untracked!(
            "mail-meeting-attendee",
            address = identities[0].as_str()
        ))
    } else {
        AnyView::new(
            view! {column{text {{text("mail-meeting-identity")}}row(class="mail-calendar-tools"){{
                identities.into_iter().map(|addr|{let label=addr.clone();let active=addr.clone();view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,toggled=Signal::derive_local(move||active==identity.get()),on:click=move |_|identity.set(addr.clone())){{label.clone()}}}.into_view()}).collect::<Vec<_>>()
            }}}},
        )
    };
    AnyView::new(view! {column(class="mail-calendar-event"){
        {who}
        {if kind==Method::Cancel{line(text("mail-meeting-cancel-info"))}else{line(gds::t_untracked!("mail-meeting-to",address=dest.as_str()))}}
        {move||saved.with(|s|s.as_ref().map(|r|line(gds::t_untracked!("mail-meeting-record",calendar=r.target.as_str(),response=text(&format!("mail-meeting-state-{}",r.response)),delivery=r.delivery.as_deref().map(|d|text(&format!("mail-queue-{d}"))).unwrap_or_else(||text("mail-meeting-no-reply")))) ))}
        {stale.then(||line(text("mail-meeting-stale")))}
        {(!stale).then(||AnyView::new(view!{column(class="mail-calendar-event"){
            {move||saved.with(|s|s.is_none()).then(||view!{column{ text {{text("mail-meeting-target")}} InputField(compact=true,label=text("mail-meeting-target"),value=field) }}.into_view())}
            row(class="mail-calendar-tools"){{
                match kind{Method::Request=>vec![button(Action::Accept,"mail-meeting-accept"),button(Action::Tentative,"mail-meeting-tentative"),button(Action::Decline,"mail-meeting-decline")],Method::Cancel=>vec![button(Action::Cancel,"mail-meeting-cancel")]}
            }}
            {move||saved.with(|s|s.as_ref().and_then(|r|r.delivery.as_deref()).is_some_and(|d|matches!(d,"queued"|"rejected"|"deferred"))).then(||view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||busy.get()||mail.offline.get()),on:click=move |_|go(None)){{text("mail-meeting-retry")}}}.into_view())}
        }}))}
        {move||(!notice.get().is_empty()).then(||line(notice.get()))}
    }})
}
