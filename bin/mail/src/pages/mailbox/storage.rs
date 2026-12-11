//! Local disk usage, folder quota and search maintenance stay available independently.
mod backup;
use super::{Mailbox, text};
use crate::features::{storage, transport::quota::Quota};
use gds::ui::settings::{SettingDescriptionProps, SettingLabelProps, SettingRowProps};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{
        DialogFooterProps, DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps,
    },
};
use zgui::prelude::*;

#[derive(Clone, Copy)]
pub(super) struct Storage {
    open: RwSignal<bool, LocalStorage>,
    busy: RwSignal<bool, LocalStorage>,
    usage: RwSignal<String, LocalStorage>,
    quota: RwSignal<String, LocalStorage>,
    result: RwSignal<String, LocalStorage>,
    generation: RwSignal<u64>,
    backup: backup::Backup,
}

fn amount(bytes: u64) -> String {
    for (unit, scale) in [("GiB", 1u64 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)] {
        if bytes >= scale {
            return format!("{:.1} {unit}", bytes as f64 / scale as f64);
        }
    }
    format!("{bytes} B")
}

fn quota_text(q: Quota) -> String {
    if !q.supported {
        return text("mail-storage-no-quota");
    }
    if q.resources.is_empty() {
        return text("mail-storage-unlimited");
    }
    q.resources
        .iter()
        .map(|r| {
            let root = if r.root.is_empty() {
                text("mail-storage-default-root")
            } else {
                r.root.clone()
            };
            let unit = match r.resource.as_str() {
                "STORAGE" | "ANNOTATION-STORAGE" => " KiB",
                _ => "",
            };
            format!(
                "{root} · {} · {}{unit} / {}{unit}",
                r.resource, r.used, r.limit
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl Storage {
    pub(super) fn new() -> Self {
        Self {
            open: RwSignal::new_local(false),
            busy: RwSignal::new_local(false),
            usage: RwSignal::new_local(String::new()),
            quota: RwSignal::new_local(String::new()),
            result: RwSignal::new_local(String::new()),
            generation: RwSignal::new(0),
            backup: backup::Backup::new(),
        }
    }
    pub(super) fn show(self, mail: Mailbox) {
        self.generation.update(|g| *g += 1);
        let g = self.generation.get_untracked();
        self.open.set(true);
        self.backup.refresh(mail);
        self.result.set(String::new());
        self.usage.set(text("mail-storage-loading"));
        mail.tasks
            .run_blocking("Measure local mail storage", storage::usage, move |r| {
                if self.generation.get_untracked() == g {
                    self.usage.set(match r {
                        Ok(v) => gds::t_untracked!(
                            "mail-storage-usage",
                            cache = amount(v.cache_bytes),
                            archive = amount(v.archive_bytes),
                            draft = amount(v.draft_bytes),
                            outbox = amount(v.outbox_bytes),
                            other = amount(v.other_bytes),
                            free = amount(v.available_bytes)
                        ),
                        Err(e) => e.to_string(),
                    });
                }
            });
        let account = mail.account.get_value();
        if !account.has_incoming() || mail.offline.get_untracked() {
            self.quota.set(text("mail-storage-quota-offline"));
            return;
        }
        self.quota.set(text("mail-storage-loading"));
        let folder = mail.folder.active.get_untracked();
        mail.tasks.run_blocking(
            "Read IMAP quota",
            move || crate::features::transport::quota::read(&account, &folder),
            move |r| {
                if self.generation.get_untracked() == g {
                    self.quota
                        .set(r.map(quota_text).unwrap_or_else(|e| e.to_string()));
                }
            },
        );
    }
    fn inspect(self, mail: Mailbox, repair: bool) {
        self.busy.set(true);
        self.result.set(text("mail-storage-loading"));
        mail.tasks.run_blocking(
            "Inspect mail search storage",
            move || {
                if repair {
                    storage::repair()
                } else {
                    storage::check()
                }
            },
            move |r| {
                self.busy.set(false);
                self.result.set(match r {
                    Ok(c) => gds::t_untracked!(
                        "mail-storage-checked",
                        headers = c.cached_headers,
                        mime = c.cached_originals,
                        indexed = c.indexed,
                        pending = c.pending
                    ),
                    Err(e) => format!("{e:#}"),
                });
            },
        );
    }
    pub(super) fn dialog(self, mail: Mailbox) -> AnyView {
        AnyView::new(
            view! {ModalDialog(open=self.open,size=DialogSize::Md){column(class="mail-folder-dialog"){
                DialogHeader { DialogTitle {{text("mail-storage-title")}} }
                scroll(class="mail-folder-scroll"){column(class="mail-org-dialog-content"){
                    SettingRow { SettingLabel {
                        text {{text("mail-storage-device")}}
                        SettingDescription {{move || self.usage.get()}}
                    }}
                    {self.backup.view(mail)}
                    SettingRow { SettingLabel {
                        text {{text("mail-storage-server")}}
                        SettingDescription {{move || self.quota.get()}}
                    }}
                    SettingRow {SettingLabel {
                    text {{text("mail-storage-index")}}
                    SettingDescription {{text("mail-storage-repair-explained")}}
                    row(class="mail-org-controls"){
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=self.busy,on:click=move |_|self.inspect(mail,false)){{text("mail-storage-check")}}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=self.busy,on:click=move |_|self.inspect(mail,true)){{text("mail-storage-repair")}}
                    }
                    text(a11y:role=zgui::vocab::Role::Status){{move||self.result.get()}}
                    }}
                }}
                DialogFooter { Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.open.set(false)){{text("mail-folder-done")}} }
            }}},
        )
    }
}
