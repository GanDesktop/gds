use super::*;
use crate::{entities::folder_roles::Role, features::transport::actions::State};
use anyhow::Result;
use ashpd::desktop::{ResponseError, file_chooser::SelectedFiles};
use std::{io::Cursor, path::PathBuf};

#[derive(Clone, Copy)]
pub(super) enum Task {
    Import,
    Eml,
    Mbox,
    Backup,
    Restore,
}
impl Task {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Import => "mail-local-import",
            Self::Eml => "mail-local-export",
            Self::Mbox => "mail-local-mbox",
            Self::Backup => "mail-local-backup",
            Self::Restore => "mail-local-restore",
        }
    }
    async fn paths(self, title: String) -> Result<Vec<PathBuf>> {
        let request = match self {
            Self::Backup | Self::Mbox => {
                SelectedFiles::save_file()
                    .title(title.as_str())
                    .current_name(if matches!(self, Self::Backup) {
                        "local-mail.sqlite3"
                    } else {
                        "mail.mbox"
                    })
                    .send()
                    .await?
            }
            _ => {
                SelectedFiles::open_file()
                    .title(title.as_str())
                    .multiple(matches!(self, Self::Import))
                    .directory(matches!(self, Self::Eml))
                    .send()
                    .await?
            }
        };
        match request.response() {
            Ok(files) => files
                .uris()
                .iter()
                .map(|uri| {
                    url::Url::parse(uri.as_str())?
                        .to_file_path()
                        .map_err(|()| anyhow::anyhow!("Expected a local file"))
                })
                .collect(),
            Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(vec![]),
            Err(e) => Err(e.into()),
        }
    }
}
impl LocalFolders {
    pub(super) fn create(self, mail: Mailbox) {
        let name = self.name.get_untracked();
        let summary = text("mail-local-created");
        self.job(mail, false, move |_| {
            Ok((summary, Some(archive::open()?.create(&name)?)))
        });
    }
    pub(super) fn capture_copy(self, mail: Mailbox, trash: Option<String>) {
        let Some(source) = self.source.get_untracked() else {
            return;
        };
        let selected = self.selected.get_untracked();
        let offline = mail.offline.get_untracked();
        let account = mail.account.get_value();
        let saved = text("mail-local-saved");
        let pending = text("mail-local-pending");
        let moved = text("mail-local-moved");
        let error = text("mail-local-remote-error");
        self.job(mail, matches!(source, Source::File(_)), move |token| {
            let status = match source {
                Source::File(bytes) => {
                    archive::open()?.put(
                        &selected,
                        &mut Cursor::new(bytes),
                        "EML",
                        None,
                        &|| token.load(Ordering::Acquire),
                    )?;
                    saved
                }
                Source::Server { folder, epoch, uid } => {
                    let result = crate::features::transport::archive_message(
                        &account,
                        &folder,
                        epoch,
                        uid,
                        &selected,
                        trash.as_deref(),
                        !offline,
                    )?;
                    if let Some(detail) = result.remote_error {
                        format!("{saved} · {error} · {detail}")
                    } else {
                        match result.remote_action {
                            Some(e) => match e.state {
                                State::Applied => moved,
                                State::Pending => pending,
                                _ => format!("{saved} · {error} · {:?} {}", e.state, e.detail),
                            },
                            None => saved,
                        }
                    }
                }
            };
            Ok((status, Some(selected)))
        });
    }
    pub(super) fn trash(self, mail: Mailbox) -> Option<String> {
        let Source::Server { folder, .. } = self.source.get()? else {
            return None;
        };
        mail.organize
            .resolve(&mail.folder.available.get(), Role::Trash)
            .filter(|name| name != &folder)
    }
    pub(super) fn choose(self, mail: Mailbox, task: Task) {
        let folder = self.selected.get_untracked();
        let title = text(task.label());
        let completed = text("mail-local-completed");
        let duplicates = text("mail-local-duplicates");
        let failures = text("mail-local-failures");
        let cancel = text("mail-file-cancelled");
        mail.files.run(
            "Choose local mail transfer path",
            task.paths(title),
            move |paths| {
                let Some(path) = paths.first().cloned() else {
                    return;
                };
                self.job(
                    mail,
                    matches!(task, Task::Import | Task::Mbox | Task::Eml),
                    move |token| {
                        let mut db = archive::open()?;
                        let run = || token.load(Ordering::Acquire);
                        let report = match task {
                            Task::Backup => {
                                db.backup(&path)?;
                                return Ok((format!("{completed} · {}", path.display()), None));
                            }
                            Task::Restore => {
                                let count = db.restore(&path)?;
                                return Ok((format!("{completed} · {count}"), None));
                            }
                            Task::Import => archive::import(&mut db, &folder, &paths, &run)?,
                            Task::Eml | Task::Mbox => archive::export(
                                &db,
                                &folder,
                                &path,
                                matches!(task, Task::Mbox),
                                &run,
                            )?,
                        };
                        let mut outcome = format!(
                            "{completed} {} · {duplicates} {} · {failures} {}",
                            report.completed,
                            report.duplicates.len(),
                            report.failures.len()
                        );
                        if report.cancelled {
                            outcome.push_str(&format!(" · {cancel}"));
                        }
                        for source in report.duplicates {
                            outcome.push_str(&format!("\n{duplicates} · {source}"));
                        }
                        for (source, error) in report.failures {
                            outcome.push_str(&format!("\n{source} · {error}"));
                        }
                        Ok((outcome, Some(folder)))
                    },
                );
            },
        );
    }
}
