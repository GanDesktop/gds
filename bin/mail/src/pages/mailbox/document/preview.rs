mod printing;
use super::super::Mailbox;
use crate::features::{
    attachment_preview::{self, Kind},
    message_files::Export,
};
use gds::{
    app::Gds,
    i18n::text_untracked as text,
    ui::{
        button::{ButtonProps, ButtonSize, ButtonVariant, IconButtonProps},
        dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
        icon::IconName,
        spinner::SpinnerProps,
    },
};
use zgui::prelude::*;
use zgui_image::ImageBytes;

#[derive(Clone)]
struct Request {
    file: Export,
    kind: Kind,
    printable: bool,
}

#[derive(Clone, Copy)]
pub(in crate::pages::mailbox) struct Preview {
    mail: Mailbox,
    request: RwSignal<Option<Request>, LocalStorage>,
    open: RwSignal<bool, LocalStorage>,
    serial: RwSignal<u64>,
    current: RwSignal<u32>,
    count: RwSignal<u32>,
    pixels: RwSignal<Option<ImageBytes>, LocalStorage>,
    fit_width: RwSignal<bool>,
    notice: RwSignal<String>,
}

impl Preview {
    pub(in crate::pages::mailbox) fn new(mail: Mailbox) -> Self {
        Self {
            mail,
            request: RwSignal::new_local(None),
            open: RwSignal::new_local(false),
            serial: RwSignal::new(0),
            current: RwSignal::new(1),
            count: RwSignal::new(0),
            pixels: RwSignal::new_local(None),
            fit_width: RwSignal::new(false),
            notice: RwSignal::new(String::new()),
        }
    }

    pub(in crate::pages::mailbox) fn picture(self, mut file: Export) {
        if file.name.trim().is_empty() {
            file.name = text("mail-image");
        }
        self.show(file, Kind::Image, 0);
    }

    pub(super) fn show(self, file: Export, kind: Kind, nesting: u8) {
        if kind == Kind::Message {
            let Some(host) = zgui::reactive::use_local_context::<super::super::desktop::Host>()
            else {
                return;
            };
            let mail = self.mail;
            let account = mail.account.get_value();
            mail.tasks.run_blocking(
                "Read attached email",
                move || crate::entities::message::Message::nested(&file.bytes, nesting),
                move |r| match r {
                    Ok(message) => host.open_document(message, account),
                    Err(e) => mail
                        .status
                        .set(format!("{} · {e}", text("mail-file-error"))),
                },
            );
            return;
        }
        self.request.set(Some(Request {
            file,
            kind,
            printable: false,
        }));
        self.open.set(true);
        self.count.set(0);
        self.load(1);
    }

    fn load(self, page: u32) {
        let Some(req) = self.request.get_untracked() else {
            return;
        };
        let serial = self.serial.get_untracked().wrapping_add(1);
        self.serial.set(serial);
        self.current.set(page);
        self.pixels.set(None);
        self.notice.set(text("mail-preview-loading"));
        let scope = Gds::current().tasks().scope();
        self.mail.tasks.run_blocking(
            "Rasterize attachment preview",
            move || attachment_preview::render(req.kind, &req.file.bytes, page, &scope),
            move |result| {
                if self.serial.try_get_untracked() != Some(serial)
                    || self.open.try_get_untracked() != Some(true)
                {
                    return;
                }
                match result {
                    Ok(p) => {
                        self.count.set(p.count);
                        self.notice
                            .set(if req.printable { String::new() } else { p.mime });
                        self.pixels.set(Some(ImageBytes::new(p.png)));
                    }
                    Err(e) => self
                        .notice
                        .set(format!("{} · {e}", text("mail-preview-failed"))),
                }
            },
        );
    }

    pub(in crate::pages::mailbox) fn view(self) -> AnyView {
        let open = self.open;
        let title = move || {
            self.request.with(|r| {
                r.as_ref()
                    .map(|r| r.file.name.clone())
                    .unwrap_or_else(|| text("mail-print-preview"))
            })
        };
        AnyView::new(view! {
            ModalDialog(open = open, size = DialogSize::Xl, class = "mail-source-dialog") {
                column(class = "mail-source-panel") {
                    DialogTitle {{title}}
                    {move || (!self.notice.with(String::is_empty)).then(|| view! {
                        row(class = "mail-org-controls") {
                            {self.pixels.with(Option::is_none).then(|| view! { Spinner(size = 14.0) }.into_view())}
                            text(class = "mail-status", a11y:role = Role::Status) {{move || self.notice.get()}}
                        }
                    })}
                    column(class = "mail-preview-stage") {
                        {move || match self.pixels.get() {
                            Some(img) => {
                                if self.fit_width.get() && self.request.with(|req|req.as_ref().is_some_and(|r|r.printable)) {
                                    AnyView::new(view! {scroll(class="mail-print-viewport") {
                                        image(class="mail-print-fit-width",src=Some(img.url()),a11y:label=title())
                                    }})
                                } else {
                                    AnyView::new(view! {image(class="mail-preview-image",src=Some(img.url()),a11y:label=title())})
                                }
                            }
                            None => AnyView::new(view! { Spinner(size = 20.0) }),
                        }}
                    }
                    row(class="mail-source-tools") {
                        {move || (self.count.get()>1).then(|| view! {
                            row(class="mail-source-tools") {
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move || self.current.get()<=1),
                                    on:click=move |_|self.load(self.current.get_untracked().saturating_sub(1))) {{text("mail-preview-previous")}}
                                text(class="mail-page-counter") {{move || format!("{} / {}",self.current.get(),self.count.get())}}
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move || self.current.get()>=self.count.get()),
                                    on:click=move |_|self.load(self.current.get_untracked()+1)) {{text("mail-preview-next")}}
                            }
                        })}
                        {self.print_actions()}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|open.set(false)) {{text("mail-close")}}
                    }
                }
            }
        })
    }
}
