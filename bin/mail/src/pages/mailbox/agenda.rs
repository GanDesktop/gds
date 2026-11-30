//! A local agenda opens beside the message so users can compare changes and return to their mail.
mod dav;
use super::Mailbox;
use crate::features::workspace::display::Preferences;
use crate::{
    entities::{calendar::scheduling::Meeting, outbox::meetings::Record},
    features::{calendar::rsvp, transport::Account},
};
use chrono::{Local, NaiveDate, NaiveDateTime};
use gds::{
    app::Gds,
    i18n::text_untracked as text,
    ui::{
        FrameProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
    },
};
use zgui::prelude::*;

pub(super) fn show(mail: Mailbox) {
    let Some(windows) = try_use_windows() else {
        return;
    };
    let account = mail.account.get_value();
    let offline = mail.offline;
    let display = mail.ui.display;
    windows.open(
        gds::ui::window::workspace_options(text("mail-meeting-agenda"), None),
        move || {
            let view = agenda(account.clone(), offline, display);
            AnyView::new(view! {Frame(without_sidebar=true){{view}}})
        },
    );
}
fn agenda(account: Account, offline: RwSignal<bool>, display: Preferences) -> AnyView {
    let account = StoredValue::new_local(account);
    let rows = RwSignal::new(Vec::<Record>::new());
    let notice = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let refresh = move || {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        notice.set(text("mail-calendar-loading"));
        let a = account.get_value();
        let task = Gds::current()
            .tasks()
            .scope()
            .spawn_blocking_named("Read local meeting calendar", move || rsvp::agenda(&a));
        drop(zgui::task::spawn_local(async move {
            let value = task
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            if busy.try_get_untracked().is_none() {
                return;
            }
            busy.set(false);
            match value {
                Ok(v) => {
                    notice.set(if v.is_empty() {
                        text("mail-meeting-empty")
                    } else {
                        String::new()
                    });
                    rows.set(v)
                }
                Err(e) => notice.set(e),
            }
        }));
    };
    refresh();
    let window = try_use_window();
    AnyView::new(view! {column(class="mail-agenda"){
        row(class="mail-agenda-bar"){
            text(class="mail-agenda-title"){{text("mail-meeting-agenda")}}
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|dav::show(account.get_value(),offline,display)){{text("mail-caldav-title")}}
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||busy.get()),on:click=move |_|refresh()){{text("mail-meeting-refresh")}}
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|{if let Some(w)=&window{w.close()}}){{text("mail-meeting-close")}}
        }
        {move || (!notice.get().is_empty()).then(||view!{text(a11y:role=Role::Status,class="mail-search-status") {{notice.get()}}})}
        scroll(class="mail-agenda-rows"){column{{
            move ||rows.get().into_iter().map(|r|{
                let dates=dates(&r.event);
                let status=text(&format!("mail-meeting-state-{}",r.response));
                let summary=if r.event.summary.is_empty(){text("mail-calendar-untitled")}else{r.event.summary};
                view!{column(class="mail-agenda-row"){text(class="mail-calendar-caption"){{format!("{} · {status}",r.target)}}text(class="mail-calendar-title"){{summary}}text{{dates}}text(class="mail-calendar-line"){{r.event.location}}}}.into_view()
            }).collect::<Vec<_>>()
        }}}
    }})
}
fn dates(e: &Meeting) -> String {
    let start = local(&e.start);
    let end = if e.timezone == "DATE" {
        NaiveDate::parse_from_str(&e.end, "%Y%m%d")
            .ok()
            .and_then(|d| d.pred_opt())
            .map(|d| d.to_string())
            .unwrap_or_default()
    } else {
        local(&e.end)
    };
    let range = if end.is_empty() || end == start {
        start
    } else {
        format!("{start} → {end}")
    };
    if range.is_empty() {
        return range;
    }
    match e.timezone.as_str() {
        "DATE" => gds::t_untracked!("mail-calendar-day", dates = range),
        "FLOATING" => gds::t_untracked!("mail-calendar-floating", dates = range),
        _ => gds::t_untracked!("mail-calendar-local", dates = range),
    }
}
fn local(raw: &str) -> String {
    if let Some(z) = raw.strip_suffix('Z')
        && let Ok(t) = NaiveDateTime::parse_from_str(z, "%Y%m%dT%H%M%S")
    {
        return t
            .and_utc()
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M %:z")
            .to_string();
    }
    if let Ok(t) = NaiveDateTime::parse_from_str(raw, "%Y%m%dT%H%M%S") {
        return t.format("%Y-%m-%d %H:%M").to_string();
    }
    NaiveDate::parse_from_str(raw, "%Y%m%d")
        .map(|d| d.to_string())
        .unwrap_or_default()
}

/// Each workspace claims due display alarms. Linked calendars refresh while online.
pub(super) fn start_reminders(mail: Mailbox) {
    use gds::ui::notifications::{Level, Report};
    let account = mail.account.get_value();
    if !account.has_incoming() {
        return;
    }
    let busy = RwSignal::new(false);
    let tick = move || {
        if busy.get_untracked() {
            return;
        }
        let a = account.clone();
        let online = !mail.offline.get_untracked();
        busy.set(true);
        mail.run_blocking(
            "Check calendar display reminders",
            move || {
                let notices = crate::features::calendar::dav::due(&a, online)?;
                Ok(
                    if notices.is_empty()
                        || !crate::features::workspace::allows(
                            &a.incoming_key()?,
                            crate::features::workspace::Notice::Reminders,
                        )
                    {
                        Vec::new()
                    } else {
                        notices
                    },
                )
            },
            move |result| {
                if busy.try_get_untracked().is_none() {
                    return;
                }
                busy.set(false);
                if let Ok(notices) = result
                    && !notices.is_empty()
                {
                    let title = text("mail-caldav-notification");
                    let banner = Gds::current().tasks().scope().spawn_named(
                        "Publish calendar reminder",
                        crate::features::calendar::dav::banner::show(title.clone()),
                    );
                    drop(zgui::task::spawn_local(async move {
                        let _ = banner.await;
                    }));
                    Report::new(Level::Info, title).details(notices).show();
                }
            },
        );
    };
    tick();
    let timer = zgui::view::time::set_interval(std::time::Duration::from_secs(30), tick);
    zgui::reactive::on_cleanup_local(move || drop(timer));
}
