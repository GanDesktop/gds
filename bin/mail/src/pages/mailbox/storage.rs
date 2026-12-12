//! Local disk usage, folder quota and search maintenance stay available independently.
mod backup;
use super::{Mailbox, text};
use crate::features::{storage, transport::quota::Quota};
use gds::ui::settings::{
    SettingActionsProps, SettingDescriptionProps, SettingLabelProps, SettingRowProps,
    SettingSectionProps,
};
use gds::ui::{
    CapacityBarProps, CapacityTone,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::FieldLabelProps,
};
use zgui::prelude::*;

#[derive(Clone, Copy)]
pub(super) struct Storage {
    busy: RwSignal<bool, LocalStorage>,
    usage: RwSignal<String, LocalStorage>,
    quota: RwSignal<String, LocalStorage>,
    quota_bars: RwSignal<Vec<(String, f32, String)>, LocalStorage>,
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

fn quota_bars(q: &Quota) -> Vec<(String, f32, String)> {
    if !q.supported {
        return Vec::new();
    }
    q.resources
        .iter()
        .filter(|r| r.limit > 0)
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
            let ratio = (r.used as f32 / r.limit as f32).clamp(0.0, 1.0);
            let readout = format!("{}{unit} / {}{unit}", r.used, r.limit);
            (format!("{root} · {}", r.resource), ratio, readout)
        })
        .collect()
}

impl Storage {
    pub(super) fn new() -> Self {
        Self {
            busy: RwSignal::new_local(false),
            usage: RwSignal::new_local(String::new()),
            quota: RwSignal::new_local(String::new()),
            quota_bars: RwSignal::new_local(Vec::new()),
            result: RwSignal::new_local(String::new()),
            generation: RwSignal::new(0),
            backup: backup::Backup::new(),
        }
    }
    pub(super) fn refresh_data(self, mail: Mailbox) {
        self.generation.update(|g| *g += 1);
        let g = self.generation.get_untracked();
        self.backup.refresh(mail);
        self.result.set(String::new());
        self.usage.set(text("mail-storage-loading"));
        self.quota_bars.set(Vec::new());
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
                    match r {
                        Ok(q) => {
                            self.quota_bars.set(quota_bars(&q));
                            self.quota.set(quota_text(q));
                        }
                        Err(e) => self.quota.set(e.to_string()),
                    }
                }
            },
        );
    }
    pub(super) fn embedded_storage(self, mail: Mailbox) -> AnyView {
        self.refresh_data(mail);
        AnyView::new(view! {
            column(class = "mail-settings-embedded") {
                SettingRow {
                    SettingLabel {
                        FieldLabel {{text("mail-storage-device")}}
                        SettingDescription {{move || self.usage.get()}}
                    }
                }
                SettingRow {
                    SettingLabel {
                        FieldLabel {{text("mail-storage-server")}}
                        SettingDescription {{move || self.quota.get()}}
                        {move || {
                            let bars = self.quota_bars.get();
                            (!bars.is_empty()).then(|| view! {
                                column(class = "mail-quota-bars") {
                                    {bars.into_iter().map(|(title, ratio, readout)| {
                                        let label = format!("{title} · {readout}");
                                        view! {
                                            column(class = "mail-quota-item") {
                                                row(class = "mail-quota-head") {
                                                    text(class = "gds-setting-description") {{title}}
                                                    text(class = "gds-setting-description mail-tabular") {{readout}}
                                                }
                                                CapacityBar(
                                                    label = label,
                                                    fraction = Some(ratio),
                                                    tone = CapacityTone::Auto,
                                                )
                                            }
                                        }.into_view()
                                    }).collect::<Vec<_>>()}
                                }
                            })
                        }}
                    }
                }
                SettingRow {
                    SettingLabel {
                        FieldLabel {{text("mail-storage-index")}}
                        SettingDescription {{text("mail-storage-repair-explained")}}
                        {move || {
                            let msg = self.result.get();
                            (!msg.is_empty()).then(|| view! {
                                text(class = "gds-setting-description", a11y:role = zgui::vocab::Role::Status) {{msg}}
                            })
                        }}
                    }
                    SettingActions {
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline, disabled = self.busy, on:click = move |_| self.inspect(mail, false)) {{text("mail-storage-check")}}
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline, disabled = self.busy, on:click = move |_| self.inspect(mail, true)) {{text("mail-storage-repair")}}
                    }
                }
                {mail.account.with_value(|a| a.has_incoming()).then(|| AnyView::new(view! {
                    column(class = "mail-settings-embedded") {
                        SettingRow {
                            SettingLabel {
                                FieldLabel {{text("mail-subscriptions")}}
                            }
                            SettingActions {
                                Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline, on:click = move |_| mail.folder_tools.show()) {{text("mail-subscriptions")}}
                            }
                        }
                        SettingRow {
                            SettingLabel {
                                FieldLabel {{text("mail-evict-title")}}
                                SettingDescription {{move || gds::t_untracked!("mail-evict-description", folder = mail.folder.active.get())}}
                            }
                            SettingActions {
                                Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline, on:click = move |_| mail.folder_tools.confirm_eviction(mail.folder.active.get_untracked())) {{text("mail-evict-confirm")}}
                            }
                        }
                        SettingSection(title = text("mail-download-title")) {
                            {mail.downloads.embedded_view(mail)}
                        }
                    }
                }))}
            }
        })
    }
    pub(super) fn embedded_backup(self, mail: Mailbox) -> AnyView {
        self.backup.refresh(mail);
        AnyView::new(view! {
            column(class = "mail-settings-embedded") {
                {self.backup.view(mail)}
                SettingRow {
                    SettingLabel {
                        FieldLabel {{text("mail-migration-title")}}
                        SettingDescription {{text("mail-migration-local-target")}}
                    }
                    SettingActions {
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline, on:click = move |_| mail.migration.show(mail)) {{text("mail-migration-title")}}
                    }
                }
            }
        })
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
}
