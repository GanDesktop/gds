use super::*;
use crate::features::backup;
use anyhow::{Context, Result};
use ashpd::desktop::{ResponseError, file_chooser::SelectedFiles};
use std::path::PathBuf;

#[derive(Clone, Copy)]
pub(super) struct Backup {
    busy: RwSignal<bool>,
    notice: RwSignal<String>,
    candidate: RwSignal<Option<(PathBuf, String)>, LocalStorage>,
    staged: RwSignal<bool>,
}
impl Backup {
    pub(super) fn new() -> Self {
        Self {
            busy: RwSignal::new(false),
            notice: RwSignal::new(String::new()),
            candidate: RwSignal::new_local(None),
            staged: RwSignal::new(false),
        }
    }
    pub(super) fn refresh(self, mail: Mailbox) {
        mail.tasks.run_blocking(
            "Check for a pending mail restore",
            backup::pending,
            move |r| {
                if let Ok(Some(p)) = r {
                    self.staged.set(true);
                    self.notice.set(gds::t_untracked!(
                        "mail-backup-ready",
                        path = p.display().to_string()
                    ));
                }
            },
        );
    }
    fn choose(self, mail: Mailbox, restoring: bool) {
        let title = text(if restoring {
            "mail-backup-open"
        } else {
            "mail-backup-create"
        });
        mail.files.run(
            "Choose a mail profile backup",
            async move {
                let picked = if restoring {
                    SelectedFiles::open_file()
                        .title(title.as_str())
                        .multiple(false)
                        .send()
                        .await?
                } else {
                    SelectedFiles::save_file()
                        .title(title.as_str())
                        .current_name("gds-mail.gdsbackup")
                        .send()
                        .await?
                };
                match picked.response() {
                    Ok(files) => Ok(Some(
                        url::Url::parse(
                            files
                                .uris()
                                .first()
                                .context("Choose a local backup file")?
                                .as_str(),
                        )?
                        .to_file_path()
                        .map_err(|()| anyhow::anyhow!("Choose a local backup file"))?,
                    )),
                    Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
                    Err(e) => Err(e.into()),
                }
            },
            move |path| {
                let Some(path) = path else { return };
                self.busy.set(true);
                self.candidate.set(None);
                self.notice.set(text("mail-backup-checking"));
                let chosen = path.clone();
                mail.tasks.run_blocking(
                    "Verify or save mail profile backup",
                    move || {
                        if restoring {
                            backup::inspect(&chosen)
                        } else {
                            backup::create(&chosen)
                        }
                    },
                    move |result| {
                        self.busy.set(false);
                        match result {
                            Ok(r) => {
                                let detail = gds::t_untracked!(
                                    "mail-backup-summary",
                                    version = r.version,
                                    files = r.files,
                                    bytes = amount(r.bytes)
                                );
                                self.notice.set(format!(
                                    "{} · {} · {}",
                                    if restoring {
                                        text("mail-backup-verified")
                                    } else {
                                        text("mail-backup-written")
                                    },
                                    path.display(),
                                    detail
                                ));
                                if restoring {
                                    self.candidate.set(Some((path, r.fingerprint)));
                                }
                            }
                            Err(e) => self.notice.set(format!("{e:#}")),
                        }
                    },
                );
            },
        );
    }
    fn confirm(self, mail: Mailbox) {
        let Some((path, fingerprint)) = self.candidate.get_untracked() else {
            return;
        };
        self.busy.set(true);
        self.notice.set(text("mail-backup-checking"));
        mail.tasks.run_blocking(
            "Prepare verified mail profile restore",
            move || backup::prepare_verified(&path, Some(&fingerprint)),
            move |r| {
                self.busy.set(false);
                match r {
                    Ok(v) => {
                        self.candidate.set(None);
                        self.staged.set(true);
                        self.notice.set(gds::t_untracked!(
                            "mail-backup-ready",
                            path = v.previous_profile.display().to_string()
                        ));
                    }
                    Err(e) => self.notice.set(format!("{e:#}")),
                }
            },
        );
    }
    fn cancel(self, mail: Mailbox) {
        self.candidate.set(None);
        if !self.staged.get_untracked() {
            self.notice.set(String::new());
            return;
        }
        self.busy.set(true);
        mail.tasks.run_blocking(
            "Cancel prepared mail restore",
            backup::cancel,
            move |r: Result<()>| {
                self.busy.set(false);
                match r {
                    Ok(()) => {
                        self.staged.set(false);
                        self.notice.set(text("mail-backup-withdrawn"));
                    }
                    Err(e) => self.notice.set(format!("{e:#}")),
                }
            },
        );
    }
    pub(super) fn view(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            column(class = "mail-settings-embedded") {
                SettingRow {
                    SettingLabel {
                        FieldLabel {{text("mail-backup-title")}}
                        SettingDescription {{text("mail-backup-contents")}}
                        {move || {
                            let msg = self.notice.get();
                            (!msg.is_empty()).then(|| view! {
                                text(class = "gds-setting-description", a11y:role = zgui::vocab::Role::Status) {{msg}}
                            })
                        }}
                    }
                    SettingActions {
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()),on:click=move |_|self.choose(mail,false)){{text("mail-backup-create")}}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()||self.staged.get()),on:click=move |_|self.choose(mail,true)){{text("mail-backup-open")}}
                    }
                }
                {move || self.candidate.get().is_some().then(|| AnyView::new(view! {
                    SettingRow {
                        SettingLabel {
                            SettingDescription {{text("mail-backup-consequences")}}
                        }
                        SettingActions {
                            Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.busy.get()),on:click=move |_|self.cancel(mail)){{text("mail-backup-cancel")}}
                            Button(size=ButtonSize::Sm,variant=ButtonVariant::Destructive,disabled=Signal::derive_local(move||self.busy.get()),on:click=move |_|self.confirm(mail)){{text("mail-backup-confirm")}}
                        }
                    }
                }))}
                {move || (self.staged.get() && self.candidate.get().is_none()).then(|| AnyView::new(view! {
                    row(class="mail-org-controls") {
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()),on:click=move |_|self.cancel(mail)){{text("mail-backup-cancel")}}
                    }
                }))}
            }
        })
    }
}
