use super::{Mailbox, text};
use crate::{
    entities::{
        message::Message,
        outbox::Decision,
        receipts::{Kind, Outcome, Receipt, Report, Request},
    },
    features::receipts::Prompt,
};
use gds::ui::{
    IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant},
};
use zgui::prelude::*;

pub(super) fn view(mail: Mailbox, message: &Message) -> Option<AnyView> {
    Some(match message.receipt.as_ref()? {
        Receipt::Report(report) => report_view(report),
        Receipt::Legacy(addresses) => {
            let addresses = addresses.clone();
            AnyView::new(view! {column(class="mail-receipt"){
                text(class="mail-receipt-head") {{text("mail-delivery-report")}}
                text {{gds::t!("mail-receipt-legacy",addresses=addresses)}}
            }})
        }
        Receipt::Unavailable => note("mail-receipt-unsupported"),
        Receipt::Request(_)
            if mail.reader.archived
                || message.remote_id.is_none()
                || !mail.account.with_value(|a| a.has_outgoing()) =>
        {
            note("mail-receipt-account-only")
        }
        Receipt::Request(request) => {
            request_view(mail, request.clone(), message.headers().to_vec())
        }
    })
}

fn note(key: &'static str) -> AnyView {
    AnyView::new(
        view! {column(class="mail-receipt"){text(class="mail-receipt-head") {{text("mail-receipt-request")}} text {{text(key)}}}},
    )
}
fn state_text(state: &Decision) -> String {
    match state {
        Decision::Pending => String::new(),
        Decision::Declined => text("mail-receipt-declined"),
        Decision::Outbox(value) if value == "accepted" => text("mail-receipt-sent"),
        Decision::Outbox(value) if value == "queued" => text("mail-receipt-queued"),
        Decision::Outbox(value) => {
            gds::t_untracked!(
                "mail-receipt-outbox-state",
                state = text(&format!("mail-queue-{value}"))
            )
        }
    }
}
fn request_view(mail: Mailbox, req: Request, headers: Vec<u8>) -> AnyView {
    let prompt = RwSignal::new_local(None::<Prompt>);
    let state = RwSignal::new_local(Decision::Pending);
    let busy = RwSignal::new(true);
    let notice = RwSignal::new(String::new());
    let account = mail.account.get_value();
    let destinations = req.destinations.join(", ");
    mail.tasks.run_blocking(
        "Read message receipt decision",
        move || Prompt::load(&account, req, &headers),
        move |result| {
            if busy.try_get_untracked().is_none() {
                return;
            }
            busy.set(false);
            match result {
                Ok((p, choice)) => {
                    prompt.set(Some(p));
                    state.set(choice);
                }
                Err(e) => notice.set(e.to_string()),
            }
        },
    );
    let pick = move |yes: bool| {
        if busy.get_untracked() || state.get_untracked() != Decision::Pending {
            return;
        }
        let Some(p) = prompt.get_untracked() else {
            return;
        };
        let account = mail.account.get_value();
        let offline = mail.offline.get_untracked();
        busy.set(true);
        mail.tasks.run_blocking(
            "Record message receipt decision",
            move || p.decide(&account, yes, offline),
            move |res| {
                if busy.try_get_untracked().is_none() {
                    return;
                }
                busy.set(false);
                match res {
                    Ok(choice) => {
                        state.set(choice);
                        notice.set(String::new());
                    }
                    Err(e) => notice.set(e.to_string()),
                }
            },
        );
    };
    AnyView::new(view! {column(class="mail-receipt"){
        text(class="mail-receipt-head") {{text("mail-receipt-request")}}
        text {{gds::t!("mail-receipt-target",addresses=destinations)}}
        {move||prompt.with(|p|p.as_ref().map(|p|view!{text(class="mail-receipt-address") {{gds::t!("mail-receipt-from",address=p.sender.as_str())}}}.into_view()))}
        {move|| (state.get()==Decision::Pending && prompt.with(|p|p.is_some())).then(||view!{row(class="mail-receipt-tools"){
            Button(size=ButtonSize::Sm, variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||busy.get()),on:click=move |_|pick(false)) {{text("mail-receipt-decline")}}
            Button(size=ButtonSize::Sm, variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||busy.get()),on:click=move |_|pick(true)) {{text("mail-receipt-send")}}
        }})}
        {move||{let msg=state_text(&state.get());(!msg.is_empty()).then(||view!{text {{msg}}})}}
        {move||(!notice.get().is_empty()).then(||view!{text(a11y:role=Role::Alert) {{move||notice.get()}}})}
    }})
}
const PER_PAGE: usize = 3;
fn report_view(report: &Report) -> AnyView {
    let raw = report.envelope.clone();
    let incomplete = report.incomplete;
    let kind = report.kind;
    let rows = StoredValue::new_local(report.recipients.clone());
    let total = report.recipients.len();
    let page = RwSignal::new(0usize);
    let expanded = RwSignal::new(false);
    let title = text(match kind {
        Kind::Delivery => "mail-delivery-report",
        Kind::Read => "mail-read-report",
        Kind::Other => "mail-receipt-other",
    });
    AnyView::new(view! {column(class="mail-receipt"){
        text(class="mail-receipt-head") {{title}}
        {move||rows.with_value(|rows| rows.iter().skip(page.get()*PER_PAGE).take(PER_PAGE).map(|r|outcome(r,expanded.get())).collect::<Vec<_>>())}
        {incomplete.then(||view!{text {{text("mail-receipt-incomplete")}}})}
        {move||(expanded.get() && !raw.is_empty()).then(||view!{text(class="mail-receipt-detail") {{raw.clone()}}})}
        row(class="mail-receipt-tools"){
            {(total>PER_PAGE).then(||AnyView::new(view!{row(class="mail-receipt-tools"){
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost, disabled=Signal::derive_local(move||page.get()==0),on:click=move |_|page.update(|p|*p=p.saturating_sub(1))) {{text("mail-previous")}}
                text {{move||format!("{} / {}",page.get()+1,total.div_ceil(PER_PAGE))}}
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move|| (page.get()+1)*PER_PAGE>=total),on:click=move |_|page.update(|p|*p+=1)) {{text("mail-next")}}
            }}))}
            {(total>0).then(||view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::FileText,a11y:expanded=move||expanded.get(),on:click=move |_|expanded.update(|v|*v = !*v)) {{text("mail-receipt-details")}}}.into_view())}
        }
    }})
}
fn outcome(row: &Outcome, expanded: bool) -> AnyView {
    let recipient = row
        .recipient
        .split_once(';')
        .map_or(row.recipient.as_str(), |(_, v)| v.trim())
        .to_owned();
    let action = match row.action.to_ascii_lowercase().as_str() {
        "failed" => text("mail-receipt-failed"),
        "delayed" => text("mail-receipt-delayed"),
        "delivered" => text("mail-receipt-delivered"),
        "relayed" => text("mail-receipt-relayed"),
        "expanded" => text("mail-receipt-expanded"),
        _ => row.action.clone(),
    };
    let action = if let Some((_, disposition)) = row.action.split_once(';') {
        let value = disposition
            .split('/')
            .next()
            .unwrap_or(disposition)
            .trim()
            .to_ascii_lowercase();
        match value.as_str() {
            "displayed" | "deleted" | "dispatched" | "processed" | "denied" | "failed" => {
                text(&format!("mail-receipt-{value}"))
            }
            _ => action,
        }
    } else {
        action
    };
    let status = [action, row.status.clone()]
        .into_iter()
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let diagnostics = row.diagnostic.clone();
    let raw = row.raw.clone();
    AnyView::new(view! {column(class="mail-receipt-row"){
        text(class="mail-receipt-address") {{recipient}}
        text {{status}}
        {(!diagnostics.is_empty()).then(||view!{text(class="mail-receipt-detail") {{diagnostics}}})}
        {expanded.then(||view!{text(class="mail-receipt-detail") {{raw}}})}
    }})
}
