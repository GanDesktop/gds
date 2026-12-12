use super::super::Mailbox;
use crate::{
    entities::{
        message::Message,
        protection::{Scheme, Verdict, detect},
    },
    features::{message_files::Export, protection as service},
};
use gds::{
    i18n::text_untracked as text,
    ui::button::{ButtonProps, ButtonSize, ButtonVariant},
};
use std::{
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use zgui::{
    prelude::*,
    reactive::{RenderEffect, on_cleanup_local},
};
#[derive(Clone, Copy)]
struct Reader {
    generation: RwSignal<u64>,
    busy: RwSignal<bool>,
    clear: RwSignal<Option<Rc<Message>>, LocalStorage>,
    expires: RwSignal<Option<Instant>>,
    length: RwSignal<u64>,
    status: RwSignal<String>,
    verdict: RwSignal<Option<Verdict>>,
}
impl Reader {
    fn hide(self) {
        self.generation.update(|v| *v = v.wrapping_add(1));
        self.clear.set(None);
        self.expires.set(None);
        self.busy.set(false);
    }
    fn set_deadline(self) {
        let n = self.length.get_untracked();
        self.expires
            .set((n > 0).then(|| Instant::now() + Duration::from_secs(n)));
    }
    fn inspect(self, mail: Mailbox, raw: Arc<[u8]>, decrypt: bool) {
        self.hide();
        self.busy.set(true);
        let id = self.generation.get_untracked();
        let account = mail.account.get_value();
        mail.tasks.run_blocking(
            "Inspect protected email",
            move || {
                let duration = service::lifetime(&account)?;
                let mut report = service::inspect(&account, &raw, decrypt)?;
                let clear = report
                    .content
                    .take()
                    .map(|v| Message::parse(&v))
                    .transpose()?;
                Ok((report, duration, clear))
            },
            move |r| {
                if self.generation.try_get_untracked() != Some(id) {
                    return;
                }
                self.busy.set(false);
                match r {
                    Ok((report, seconds, msg)) => {
                        self.verdict.set(Some(report.verdict));
                        self.status.set(
                            [report.signer.unwrap_or_default(), report.detail]
                                .into_iter()
                                .filter(|v| !v.is_empty())
                                .collect::<Vec<_>>()
                                .join(" · "),
                        );
                        self.length.set(seconds);
                        if let Some(m) = msg {
                            self.clear.set(Some(Rc::new(m)));
                            self.set_deadline();
                        }
                    }
                    Err(e) => self.status.set(e.to_string()),
                }
            },
        );
    }
    fn content(self, mail: Mailbox) -> AnyView {
        let preview = super::preview::Preview::new(mail);
        AnyView::new(view! {
            column(class = "mail-protected-body") {
                {move || self.clear.get().map(|m| {
                    let marks = crate::widgets::message_body::Marks::new("", 0);
                    let picture = zgui::reactive::UnsyncCallback::new(move |(name, bytes)| {
                        preview.picture(Export { name, bytes });
                    });
                    let body = super::super::reader::simplified(&m, &marks, picture, move |link| {
                        mail.open_link(link)
                    });
                    let files = super::attachments::list(&m, mail.files, preview);
                    AnyView::new(view! {
                        column(class = "mail-protected-body") {
                            {body}
                            {files}
                        }
                    })
                })}
                {preview.view()}
            }
        })
    }
}
pub(super) fn view(mail: Mailbox, msg: &Message) -> Option<AnyView> {
    let scheme = detect(&msg.raw)?;
    let raw = Arc::clone(&msg.raw);
    let reader = Reader {
        generation: RwSignal::new(0),
        busy: RwSignal::new(false),
        clear: RwSignal::new_local(None),
        expires: RwSignal::new(None),
        length: RwSignal::new(60),
        status: RwSignal::new(String::new()),
        verdict: RwSignal::new(None),
    };
    let clock = zgui::view::time::set_interval(Duration::from_secs(1), move || {
        if reader
            .expires
            .get_untracked()
            .is_some_and(|t| Instant::now() >= t)
        {
            reader.hide();
        }
    });
    let hidden = RenderEffect::new(move |_| {
        if mail.draft.visible.get()
            || mail.subpage().is_some()
            || mail.search.is_open()
            || !mail.reader.in_workspace(mail.archive.open.get())
            || mail.conversations.is_open()
            || (mail.single_pane.get() && !mail.reader.showing_reader.get())
        {
            reader.hide();
        }
    });
    on_cleanup_local(move || {
        drop(clock);
        drop(hidden);
    });
    reader.inspect(mail, Arc::clone(&raw), false);
    let title = move || {
        format!(
            "{} · {}",
            if scheme == Scheme::OpenPgp {
                "OpenPGP"
            } else {
                "S/MIME"
            },
            reader
                .verdict
                .get()
                .map_or_else(|| text("mail-crypto-checking"), |v| text(v.label()))
        )
    };
    Some(AnyView::new(view! {column(class="mail-calendar"){
        text(class="mail-calendar-title",a11y:role=Role::Status,a11y:label=title){{title}}
        {move||(!reader.status.get().is_empty()).then(||view!{text(class="mail-search-status",a11y:role=Role::Status,a11y:label=move||reader.status.get()){{reader.status.get()}}})}
        row(class="mail-calendar-tools"){
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||reader.busy.get()),on:click=move|_|reader.inspect(mail,Arc::clone(&raw),true)){{text("mail-crypto-inspect")}}
            {move||reader.clear.with(Option::is_some).then(||AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move|_|reader.hide()){{text("mail-crypto-hide")}}}))}
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move|_|{
                let seconds=match reader.length.get_untracked(){60=>300,300=>0,_=>60};
                let a=mail.account.get_value();mail.tasks.run_blocking("Set protected message display duration",move||service::set_lifetime(&a,seconds),move|r|{
                    if reader.length.try_get_untracked().is_none(){return}match r{Ok(())=>{reader.length.set(seconds);if reader.clear.with_untracked(Option::is_some){reader.set_deadline();}},Err(e)=>reader.status.set(e.to_string())}
                });
            }){{move||text(match reader.length.get(){60=>"mail-crypto-minute",300=>"mail-crypto-five",_=>"mail-crypto-until-close"})}}
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move|_|match scheme{Scheme::OpenPgp=>super::super::openpgp::show(mail),Scheme::Smime=>super::super::smime::show(mail)}){{text(if scheme==Scheme::OpenPgp{"mail-crypto-keys"}else{"mail-crypto-certs"})}}
        }
        {reader.content(mail)}
        text(class="mail-calendar-caption"){{text("mail-crypto-coverage")}}
    }}))
}
