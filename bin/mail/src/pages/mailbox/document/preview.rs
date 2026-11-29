use super::super::Mailbox;
use crate::features::{
    attachment_preview::{self, Kind},
    message_files::Export,
};
use gds::{
    app::Gds,
    i18n::text_untracked as text,
    ui::{
        button::{ButtonProps, ButtonSize, ButtonVariant},
        dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
    },
};
use zgui::prelude::*;
use zgui_image::ImageBytes;

#[derive(Clone)]
struct Request {
    file: Export,
    kind: Kind,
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
    notice: RwSignal<String>,
}

impl Preview {
    pub(super) fn new(mail: Mailbox) -> Self {
        Self {
            mail,
            request: RwSignal::new_local(None),
            open: RwSignal::new_local(false),
            serial: RwSignal::new(0),
            current: RwSignal::new(1),
            count: RwSignal::new(0),
            pixels: RwSignal::new_local(None),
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
            let Some(windows) = try_use_windows() else {
                return;
            };
            let mail = self.mail;
            mail.run_blocking(
                "Read attached email",
                move || crate::entities::message::Message::nested(&file.bytes, nesting),
                move |r| match r {
                    Ok(message) => mail.open_document(windows, message),
                    Err(e) => mail
                        .status
                        .set(format!("{} · {e}", text("mail-file-error"))),
                },
            );
            return;
        }
        self.request.set(Some(Request { file, kind }));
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
        self.mail.run_blocking(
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
                        self.notice.set(p.mime);
                        self.pixels.set(Some(ImageBytes::new(p.png)));
                    }
                    Err(e) => self
                        .notice
                        .set(format!("{} · {e}", text("mail-preview-failed"))),
                }
            },
        );
    }

    pub(super) fn view(self) -> AnyView {
        let open = self.open;
        let title = move || {
            self.request
                .with(|r| r.as_ref().map(|r| r.file.name.clone()).unwrap_or_default())
        };
        AnyView::new(view! {
            ModalDialog(open=open,size=DialogSize::Lg,class="mail-source-dialog") {
                column(class="mail-source-panel") {
                    DialogTitle {{title}}
                    text(class="mail-status") {{move || self.notice.get()}}
                    {move || self.pixels.get().map(|img| view! { image(class="mail-preview-image",src=Some(img.url()),a11y:label=title()) })}
                    row(class="mail-source-tools") {
                        {move || (self.count.get()>1).then(|| view! {
                            row(class="mail-source-tools") {
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move || self.current.get()<=1),
                                    on:click=move |_|self.load(self.current.get_untracked().saturating_sub(1))) {{text("mail-preview-previous")}}
                                text {{move || format!("{} / {}",self.current.get(),self.count.get())}}
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move || self.current.get()>=self.count.get()),
                                    on:click=move |_|self.load(self.current.get_untracked()+1)) {{text("mail-preview-next")}}
                            }
                        })}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|open.set(false)) {{text("mail-close")}}
                    }
                }
            }
        })
    }
}
