use super::{Export, FileActions, OpenMode, Saved, message_files, text};
use crate::{
    features::transport::attachments::{Letter, Part},
    shared::transfer::Control,
};
use anyhow::Result;
use gds::{
    app::Gds,
    ui::button::{ButtonProps, ButtonSize, ButtonVariant},
};
use std::{io::Write, path::Path};
use zgui::prelude::*;
use zgui_ui::ProgressProps;

#[derive(Clone)]
pub(in crate::pages::mailbox::document) enum Source {
    Cached(Export),
    Remote(Letter, Part),
}
impl Source {
    pub fn name(&self) -> &str {
        match self {
            Self::Cached(e) => &e.name,
            Self::Remote(_, p) => &p.name,
        }
    }
    fn stream(&self, out: &mut dyn Write, control: &Control) -> Result<()> {
        match self {
            Self::Cached(e) => e.stream(out, control),
            Self::Remote(l, p) => l.stream(p, out, control),
        }
    }
    pub(super) fn write(&self, path: &Path, replace: bool, control: &Control) -> Result<Saved> {
        message_files::save_stream(path, replace, control, |out| self.stream(out, control))
    }
}

#[derive(Clone)]
pub(super) struct Active {
    pub name: String,
    pub control: Control,
    body: bool,
}

impl FileActions {
    pub(in crate::pages::mailbox::document) fn start<T: Send + 'static>(
        self,
        name: String,
        work: impl FnOnce(&Control) -> Result<T> + Send + 'static,
        done: impl FnOnce(T) + 'static,
    ) {
        self.start_transfer(name, false, work, done);
    }
    pub(in crate::pages::mailbox) fn selection_changed(self) {
        if let Some(task) = self.active.get_untracked()
            && task.body
        {
            self.serial.update(|id| *id = id.wrapping_add(1));
            task.control.cancel();
            self.active.set(None);
        }
    }
    pub(in crate::pages::mailbox) fn start_body<T: Send + 'static>(
        self,
        work: impl FnOnce(&Control) -> Result<T> + Send + 'static,
        done: impl FnOnce(T) + 'static,
    ) {
        self.start_transfer(text("mail-download-body"), true, work, done);
    }
    fn start_transfer<T: Send + 'static>(
        self,
        name: String,
        body: bool,
        work: impl FnOnce(&Control) -> Result<T> + Send + 'static,
        done: impl FnOnce(T) + 'static,
    ) {
        if self.choosing.get_untracked() || self.pending.with_untracked(Option::is_some) {
            return;
        }
        if let Some(current) = self.active.get_untracked() {
            if !current.body || body {
                return;
            }
            current.control.cancel();
        }
        if body {
            self.status.set(text("mail-body-loading"));
        }
        let serial = self.serial.get_untracked().wrapping_add(1);
        self.serial.set(serial);
        let control = Control::new();
        let mut updates = control.observe();
        self.progress.set((0, None));
        self.active.set(Some(Active {
            name,
            control: control.clone(),
            body,
        }));
        self.owner.with_value(|o| {
            o.with(|| {
                drop(zgui::task::spawn_local(async move {
                    while updates.changed().await.is_ok() {
                        if self.serial.try_get_untracked() != Some(serial) {
                            break;
                        }
                        let progress = *updates.borrow_and_update();
                        if self.progress.try_update(|p| *p = progress).is_none() {
                            break;
                        }
                    }
                }));
            })
        });
        let scope = Gds::current().tasks().scope();
        let task = control.clone();
        self.run(
            "Transfer message attachment",
            async move {
                Ok(scope
                    .spawn_blocking_named("Transfer attachment bytes", move || work(&task))
                    .await?)
            },
            move |result| {
                if self.serial.get_untracked() != serial {
                    return;
                }
                self.active.set(None);
                if control.cancelled() {
                    self.status.set(text("mail-file-cancelled"));
                    return;
                }
                match result {
                    Ok(value) => done(value),
                    Err(e) => self
                        .status
                        .set(format!("{} · {e:#}", text("mail-file-error"))),
                }
            },
        );
    }
    pub(in crate::pages::mailbox::document) fn open_remote(self, source: Source) {
        self.open_source(source, OpenMode::ChooseApplication);
    }
    pub(super) fn open_source(self, source: Source, mode: OpenMode) {
        let name = source.name().to_owned();
        self.start(
            name.clone(),
            move |control| {
                message_files::viewer_stream(&name, control, |out| source.stream(out, control))
            },
            move |path| self.open_path(path, mode),
        );
    }
    pub(crate) fn transfer_bar(self) -> AnyView {
        AnyView::new(move || {
            self.active.get().map(|task| {
            let label=task.name.clone();
            let note=move||{
                let (received,total)=self.progress.get();
                match total {
                    Some(total) => gds::t_untracked!("mail-transfer-bytes", name=task.name.as_str(), received=received.to_string(), total=total.to_string()),
                    None => gds::t_untracked!("mail-transfer-preparing", name=task.name.as_str()),
                }
            };
            let percent=Signal::derive_local(move||{
                let (received,total)=self.progress.get();
                total.filter(|&size|size>0).map(|size|(100.0*received as f64 / size as f64).min(100.0))
            });
            view! {
                row(class="mail-transfer-bar") {
                    column(class="mail-transfer-progress") {
                        text(a11y:role=Role::Status) {{note}}
                        Progress(label=label, value=percent)
                    }
                    Button(size=ButtonSize::Sm, variant=ButtonVariant::Outline, on:click=move |_|task.control.cancel()) {{text("mail-file-cancel")}}
                }
            }.into_view()
        })
        })
    }
}
