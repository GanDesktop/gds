use super::Draft;
use crate::entities::attachment::Attachment;
use anyhow::{Context, Result};
use ashpd::desktop::{ResponseError, file_chooser::SelectedFiles};
use gds::{
    app::Gds,
    i18n::text_untracked as text,
    ui::{TagProps, TagSize, drag::drop_target_attrs, icon::IconName},
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use uuid::Uuid;
use zgui::{prelude::*, reactive::UnsyncCallback};

impl Draft {
    pub(super) fn drop_attrs(self) -> Attrs {
        drop_target_attrs(
            Signal::stored_local(false),
            Some(UnsyncCallback::new(move |(paths, _)| {
                self.import_files(self.local.active.get_untracked(), paths)
            })),
        )
    }
    pub(super) fn choose_files(self) {
        let title = text("mail-compose-attach");
        let id = self.local.active.get_untracked();
        let task =
            Gds::current()
                .tasks()
                .scope()
                .spawn_named("Select mail attachments", async move {
                    let request = SelectedFiles::open_file()
                        .title(title.as_str())
                        .multiple(true)
                        .send()
                        .await?;
                    match request.response() {
                        Ok(files) => files
                            .uris()
                            .iter()
                            .map(|u| {
                                url::Url::parse(u.as_str())?
                                    .to_file_path()
                                    .map_err(|()| anyhow::anyhow!("Choose a local file"))
                            })
                            .collect::<Result<Vec<_>>>(),
                        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(vec![]),
                        Err(e) => Err(e.into()),
                    }
                });
        self.tasks.with_owner(|| {
            drop(zgui::task::spawn_local(async move {
                match task.await.map_err(anyhow::Error::from).and_then(|r| r) {
                    Ok(paths) => self.import_files(id, paths),
                    Err(e) => self
                        .status
                        .set(format!("{} · {e}", text("mail-compose-attach-failed"))),
                }
            }));
        });
    }
    fn import_files(self, id: Uuid, paths: Vec<PathBuf>) {
        if paths.is_empty()
            || self.loading.get_untracked()
            || self.sending.get_untracked()
            || self.importing.get_untracked().is_some()
        {
            return;
        }
        self.importing.set(Some(id));
        self.progress.set(text("mail-compose-reading-files"));
        let (tx, mut rx) = tokio::sync::watch::channel(String::new());
        let task = Gds::current().tasks().scope().spawn_blocking_named(
            "Snapshot mail attachments",
            move || {
                let total = paths.len();
                let mut added = Vec::new();
                let mut failures = Vec::new();
                for (index, path) in paths.iter().enumerate() {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let mut last = Instant::now();
                    tx.send_replace(format!("{}/{} · {name}", index + 1, total));
                    let result = Attachment::snapshot(path, |done, size| {
                        if last.elapsed() >= Duration::from_millis(100) {
                            tx.send_replace(format!(
                                "{}/{} · {name} · {}%",
                                index + 1,
                                total,
                                done.saturating_mul(100) / size.max(1)
                            ));
                            last = Instant::now();
                        }
                    })
                    .with_context(|| path.display().to_string());
                    match result {
                        Ok(a) => added.push(a),
                        Err(e) => failures.push(format!("{e:#}")),
                    }
                }
                (added, failures)
            },
        );
        self.tasks.with_owner(|| {
            drop(zgui::task::spawn_local(async move {
                while rx.changed().await.is_ok() {
                    self.progress.set(rx.borrow_and_update().clone());
                }
            }));
            drop(zgui::task::spawn_local(async move {
                match task.await {
                    Ok((added, failures)) => {
                        if !added.is_empty() {
                            if self.local.active.get_untracked() == id {
                                self.form.attachments.update(|a| a.extend(added));
                                self.edited();
                            } else {
                                let existing = self.local.entries.with_untracked(|entries| {
                                    entries
                                        .iter()
                                        .find(|e| e.id == id)
                                        .map(|e| e.fields.clone())
                                });
                                let mut fields = existing.unwrap_or_default();
                                fields.attachments.extend(added);
                                self.local.save(id, fields, self.tasks);
                            }
                        }
                        if !failures.is_empty() {
                            self.status.set(format!(
                                "{} · {}",
                                text("mail-compose-attach-failed"),
                                failures.join(" · ")
                            ));
                        }
                    }
                    Err(e) => self.status.set(e.to_string()),
                }
                self.importing.set(None);
            }));
        });
    }
    pub(super) fn attachment_list(self) -> AnyView {
        AnyView::new(move || {
            let items = self
                .form
                .attachments
                .get()
                .into_iter()
                .filter(|a| a.inline.is_none())
                .collect::<Vec<_>>();
            let import = self.importing.get() == Some(self.local.active.get());
            if items.is_empty() && !import {
                return AnyView::new(());
            }
            AnyView::new(view! {row(class="mail-compose-attachments"){
                {items.into_iter().map(|a|{
                    let id=a.id;
                    let caption=format!("{} · {}",a.name,super::super::document::format_bytes(a.size));
                    let remove=format!("{} · {}",text("mail-compose-remove-attachment"),a.name);
                    AnyView::new(view! {
                        Tag(
                            size = TagSize::Md,
                            outline = true,
                            icon = IconName::Paperclip,
                            closable = true,
                            close_label = remove,
                            disabled = Signal::derive_local(move || self.sending.get()),
                            on_close = UnsyncCallback::new(move |()| {
                                self.form.attachments.update(|items| items.retain(|item| item.id != id));
                                self.edited();
                            }),
                        ) {{caption}}
                    })
                }).collect::<Vec<_>>()}
                {import.then(|| view!{text(a11y:role=Role::Status){{move||self.progress.get()}}})}
            }})
        })
    }
}
