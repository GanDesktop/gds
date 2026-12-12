use super::{Export, FileActions, OpenMode, Saved, message_files, text};
use crate::{
    features::transport::attachments::{Letter, Part},
    shared::transfer::Control,
};
use anyhow::Result;
use gds::{app::Gds, ui::button::ButtonSize};
use std::{io::Write, path::Path};
use zgui::prelude::*;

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
    pub(in crate::pages::mailbox) fn has_active(self) -> bool {
        self.active.with(Option::is_some)
    }

    pub(in crate::pages::mailbox) fn transfer_entry(self) -> AnyView {
        use gds::ui::{CapacityBarProps, CapacityTone, IconButtonProps, IconName};
        AnyView::new(move || {
            self.active.get().map(|task| {
                let name = task.name.clone();
                let control = task.control.clone();
                let summary = Signal::derive_local(move || {
                    let (received, total) = self.progress.get();
                    match total {
                        Some(total) if total > 0 => {
                            let pct = ((100.0 * received as f64 / total as f64).round()).min(100.0);
                            format!(
                                "{pct:.0}% · {} / {}",
                                format_bytes(received),
                                format_bytes(total)
                            )
                        }
                        _ => gds::t_untracked!("mail-transfer-preparing", name = name.as_str()),
                    }
                });
                let fraction = Signal::derive_local(move || {
                    let (received, total) = self.progress.get();
                    total
                        .filter(|&size| size > 0)
                        .map(|size| (received as f32 / size as f32).clamp(0.0, 1.0))
                });
                view! {
                    column(class = "mail-popover-transfer-row") {
                        row(class = "mail-popover-transfer-head") {
                            text(class = "mail-popover-row-title") {{task.name}}
                            IconButton(
                                icon = IconName::X,
                                size = ButtonSize::IconXs,
                                label = text("mail-file-cancel"),
                                on:click = move |_| control.cancel(),
                            )
                        }
                        CapacityBar(
                            label = summary,
                            fraction = fraction,
                            embedded = true,
                            tone = CapacityTone::Normal,
                        )
                    }
                }
                .into_view()
            })
        })
    }
}

pub(in crate::pages::mailbox) fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.1} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}
