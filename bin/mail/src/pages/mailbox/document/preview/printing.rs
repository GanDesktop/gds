use super::*;
use crate::{
    entities::inbox::conversation::{Location, Thread},
    features::{
        printing::{self, Labels},
        transport::{self, Account},
    },
};

enum Source {
    Original(std::sync::Arc<[u8]>),
    Rows {
        account: Box<Account>,
        rows: Vec<Vec<Location>>,
        online: bool,
    },
}

impl Preview {
    pub(in crate::pages::mailbox) fn print_current(self) {
        let mail = self.mail;
        let messages = mail.reader.messages.get_untracked();
        let Some(m) = messages.get(mail.reader.selected.get_untracked()) else {
            return;
        };
        let source = if m.body_cached {
            Source::Original(m.raw.clone())
        } else if let Some((epoch, uid)) = m.remote_id {
            self.rows(vec![vec![Location {
                folder: mail.folder.active.get_untracked(),
                epoch,
                uid,
            }]])
        } else {
            return;
        };
        self.prepare_print(m.subject.clone(), source);
    }
    fn rows(self, rows: Vec<Vec<Location>>) -> Source {
        Source::Rows {
            account: Box::new(self.mail.account.get_value()),
            rows,
            online: !self.mail.offline.get_untracked(),
        }
    }
    pub(in crate::pages::mailbox) fn print_thread(self, thread: &Thread) {
        self.prepare_print(
            thread.summary.subject.clone(),
            self.rows(thread.rows.iter().map(|row| row.copies.clone()).collect()),
        );
    }
    fn prepare_print(self, subject: String, source: Source) {
        self.fit_width.set(false);
        self.request.set(None);
        self.pixels.set(None);
        self.count.set(0);
        self.open.set(true);
        self.notice.set(text("mail-print-preparing"));
        let serial = self.serial.get_untracked().wrapping_add(1);
        self.serial.set(serial);
        let app = Gds::current();
        let labels = Labels {
            lang: app.i18n().language_untracked().locale(),
            from: text("mail-from"),
            to: text("mail-to"),
            cc: text("mail-cc"),
            bcc: text("mail-bcc"),
            date: text("mail-print-date"),
            reply_to: text("mail-print-reply-to"),
            attachments: text("mail-print-attachments"),
            untitled: text("mail-no-subject"),
        };
        let scope = app.tasks().scope();
        self.mail.tasks.run_blocking(
            "Paginate mail for printing",
            move || match source {
                Source::Original(raw) => printing::render([Ok(raw)], &subject, labels, &scope),
                Source::Rows {
                    account,
                    rows,
                    online,
                } => printing::render(
                    transport::conversation_originals(&account, rows, online)?,
                    &subject,
                    labels,
                    &scope,
                ),
            },
            move |result| {
                if self.serial.try_get_untracked() != Some(serial)
                    || self.open.try_get_untracked() != Some(true)
                {
                    return;
                }
                match result {
                    Ok(file) => {
                        self.request.set(Some(Request {
                            file,
                            kind: Kind::Pdf,
                            printable: true,
                        }));
                        self.load(1);
                    }
                    Err(e) => self
                        .notice
                        .set(format!("{} · {e:#}", text("mail-preview-failed"))),
                }
            },
        );
    }
    pub(super) fn print_actions(self) -> AnyView {
        AnyView::new(view! {
            for _file in move || self.request.with(|r|r.as_ref().is_some_and(|r|r.printable)).then_some(()), key=|_:&()|() {
                IconButton(size=ButtonSize::IconSm, icon=IconName::UnfoldHorizontal,
                    active=Signal::derive_local(move ||self.fit_width.get()),
                    label=Signal::derive_local(move ||text(if self.fit_width.get() {"mail-print-fit-page"} else {"mail-print-fit-width"})),
                    on:click=move |_|self.fit_width.update(|v| *v = !*v))
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|{
                    if let Some(req)=self.request.get_untracked(){self.mail.files.save(req.file);}
                }) {{text("mail-print-save")}}
                Button(size=ButtonSize::Sm,on:click=move |_|{
                    if let Some(req)=self.request.get_untracked(){
                        self.mail.files.run("Print mail through the desktop portal",printing::system(req.file, self.mail.tasks.scope()),move|accepted|{
                            if accepted{self.notice.set(text("mail-print-submitted"));}
                        });
                    }
                }) {{text("mail-print-system")}}
            }
        })
    }
}
