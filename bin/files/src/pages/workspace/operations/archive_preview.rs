//! Open-with default dispatch and read-only single-file / nested-archive preview extraction.

use std::ffi::OsStr;

use gds::service::{
    archive::{self, ArchiveAddress, ArchiveFormat, ArchivePath, EntryKind, Error as ArchiveError},
    desktop::{OpenMode, mime_apps},
};

use super::super::{
    navigation::Navigator,
    state::{
        context::Context,
        model::{ArchiveRow, archive_task_key},
    },
};
use super::launch::RecentPolicy;
use super::lifecycle::Lifecycle;
use crate::{
    entities::{
        file::{
            directory::{self, MimeGeneration},
            ui::EntryPresentation,
        },
        location::Location,
    },
    features::file_operations::PreviewDirGuard,
    shared::{DESKTOP_ENTRY_ID, i18n},
};

/// Maximum uncompressed byte size allowed for single-file archive previews (512 MiB).
pub(in crate::pages::workspace) const MAX_ARCHIVE_PREVIEW_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) enum ArchiveOpenDecision {
    BrowseInFiles,
    OpenExternal,
}

/// Pure decision rule for opening a local file that may be a supported archive.
pub(in crate::pages::workspace) fn decide_archive_open(
    detected_format: Option<ArchiveFormat>,
    default_app: &mime_apps::DefaultApp,
    self_desktop_id: &str,
) -> ArchiveOpenDecision {
    if detected_format.is_none() {
        return ArchiveOpenDecision::OpenExternal;
    }
    if default_app.is_none_or_app(self_desktop_id) {
        ArchiveOpenDecision::BrowseInFiles
    } else {
        ArchiveOpenDecision::OpenExternal
    }
}

const fn canonical_archive_mime(format: ArchiveFormat) -> &'static str {
    match format {
        ArchiveFormat::Zip => "application/zip",
        ArchiveFormat::Tar => "application/x-tar",
        ArchiveFormat::TarGz => "application/x-compressed-tar",
        ArchiveFormat::TarBz2 => "application/x-bzip-compressed-tar",
        ArchiveFormat::TarXz => "application/x-xz-compressed-tar",
        ArchiveFormat::TarZst => "application/x-zstd-compressed-tar",
        ArchiveFormat::SevenZ => "application/x-7z-compressed",
        ArchiveFormat::SingleGz => "application/gzip",
        ArchiveFormat::SingleBz2 => "application/x-bzip2",
        ArchiveFormat::SingleXz => "application/x-xz",
        ArchiveFormat::SingleZst => "application/zstd",
    }
}

pub(in crate::pages::workspace) fn is_candidate_archive_name(path: &std::path::Path) -> bool {
    path.file_name()
        .and_then(archive::detect_format_from_name)
        .is_some()
}

enum PreviewOutcome {
    Ready {
        path: std::path::PathBuf,
        is_nested_archive: bool,
    },
    Failed(ArchiveError),
}

pub(in crate::pages::workspace) struct ArchivePreviewOps<'a>(pub &'a Context);

impl ArchivePreviewOps<'_> {
    pub(in crate::pages::workspace) fn open_local_maybe_archive(
        &self,
        entry: directory::Entry,
        new_tab: bool,
    ) {
        let path = entry.path.clone();
        let entry_mime = entry
            .details
            .display_content()
            .and_then(|content| content.mime.as_ref().map(|mime| mime.to_string()));
        let mime_gen = MimeGeneration::current();
        let inspect_path = path.clone();

        self.0.blocking(
            "Resolve archive open handler",
            move || {
                let detected = archive::detect_format(&inspect_path).ok().flatten();
                let Some(format) = detected else {
                    return Ok(ArchiveOpenDecision::OpenExternal);
                };
                let mime = entry_mime
                    .or_else(|| {
                        inspect_path
                            .file_name()
                            .and_then(|name| mime_gen.detect_from_name(name))
                            .and_then(|ct| ct.mime.as_ref().map(|mime| mime.to_string()))
                    })
                    .unwrap_or_else(|| canonical_archive_mime(format).to_owned());
                let db = mime_gen.dataset();
                let default_app = mime_apps::default_app_for_mime(&mime, Some(&db));
                Ok(decide_archive_open(
                    Some(format),
                    &default_app,
                    DESKTOP_ENTRY_ID,
                ))
            },
            move |ctx, result| match result {
                Ok(ArchiveOpenDecision::BrowseInFiles) => {
                    let loc = Location::Archive(ArchiveAddress::root(path));
                    let navigator = Navigator(ctx);
                    if new_tab {
                        navigator.new_tab(Some(loc));
                    } else {
                        navigator.open(loc);
                    }
                }
                Ok(ArchiveOpenDecision::OpenExternal) | Err(_) => {
                    Lifecycle(ctx).open_file(path, OpenMode::DefaultApplication);
                }
            },
        );
    }

    pub(in crate::pages::workspace) fn activate_archive_row(&self, row: ArchiveRow, new_tab: bool) {
        match row.meta.kind {
            EntryKind::Directory => {
                let loc = Location::Archive(row.address);
                let navigator = Navigator(self.0);
                if new_tab {
                    navigator.new_tab(Some(loc));
                } else {
                    navigator.open(loc);
                }
            }
            EntryKind::File => {
                self.preview_archive_file(row, new_tab);
            }
            EntryKind::SymbolicLink | EntryKind::Other => {}
        }
    }

    pub(in crate::pages::workspace) fn preview_archive_file(&self, row: ArchiveRow, new_tab: bool) {
        if row
            .meta
            .size
            .is_some_and(|size| size > MAX_ARCHIVE_PREVIEW_BYTES)
        {
            let limit = EntryPresentation::format_size(MAX_ARCHIVE_PREVIEW_BYTES);
            self.0.report_notice(gds::t_untracked!(
                "archive-preview-too-large",
                limit = limit
            ));
            return;
        }

        let tab_id = self.0.read_untracked(|state| state.tab().id);
        let task_key = archive_task_key(tab_id);
        let Some(lease) = self.0.acquire_cancellable_task(
            task_key.clone(),
            i18n::text_untracked("archive-extracting-preview"),
        ) else {
            return;
        };
        self.0
            .set_background_task_detail(&task_key, Some(row.meta.name.clone()));

        let scope = self.0.scope();
        let cancel = lease.token();
        let previews = self.0.services().previews.clone();
        let archive_path = row.address.archive_path().to_path_buf();
        let inner_path = row.address.inner().clone();
        let file_name = ArchivePath::sanitize_file_name(&row.meta.name)
            .or_else(|| {
                row.address
                    .inner()
                    .file_name()
                    .and_then(ArchivePath::sanitize_file_name)
            })
            .unwrap_or_else(|| "preview".to_owned());
        let password = self.0.services().archives.password(&archive_path);
        let row_for_retry = row.clone();
        let archive_path_for_retry = archive_path.clone();

        self.0.work(
            "Extract archive preview",
            async move {
                let store = match previews.store_named("archive-preview") {
                    Ok(store) => store,
                    Err(err) => return Ok(PreviewOutcome::Failed(ArchiveError::Io(err))),
                };
                let alloc_res = scope
                    .spawn_blocking_named("Allocate archive preview dir", move || store.allocate())
                    .await;
                let dir = match alloc_res {
                    Ok(Ok(dir)) => dir,
                    Ok(Err(err)) => return Ok(PreviewOutcome::Failed(ArchiveError::Io(err))),
                    Err(_) => return Ok(PreviewOutcome::Failed(ArchiveError::Cancelled)),
                };
                let mut guard = PreviewDirGuard::new(scope.clone(), dir);
                let Some(dir_path) = guard.path().map(std::path::Path::to_path_buf) else {
                    return Ok(PreviewOutcome::Failed(ArchiveError::Cancelled));
                };
                let dest_file = dir_path.join(OsStr::new(&file_name));

                let extract_dest = dest_file.clone();
                let extract_cancel = cancel.clone();
                let extract_res = scope
                    .spawn_blocking_named("Extract single archive entry", move || {
                        archive::extract_single_to_file(
                            &archive_path,
                            &inner_path,
                            &extract_dest,
                            password.as_deref(),
                            MAX_ARCHIVE_PREVIEW_BYTES,
                            &extract_cancel,
                        )
                    })
                    .await;

                match extract_res {
                    Ok(Ok(_bytes)) => {}
                    Ok(Err(err)) => {
                        guard.cleanup_now().await;
                        return Ok(PreviewOutcome::Failed(err));
                    }
                    Err(_) => {
                        guard.cleanup_now().await;
                        return Ok(PreviewOutcome::Failed(ArchiveError::Cancelled));
                    }
                }

                if cancel.is_cancelled() {
                    guard.cleanup_now().await;
                    return Ok(PreviewOutcome::Failed(ArchiveError::Cancelled));
                }

                let Some(dir) = guard.take() else {
                    return Ok(PreviewOutcome::Failed(ArchiveError::Cancelled));
                };
                let seal_res = scope
                    .spawn_blocking_named("Seal archive preview", move || {
                        let sealed_path = dir.seal_and_register(&dest_file)?;
                        let is_nested_archive = archive::detect_format(&sealed_path)
                            .ok()
                            .flatten()
                            .is_some();
                        Ok::<_, std::io::Error>((sealed_path, is_nested_archive))
                    })
                    .await;

                match seal_res {
                    Ok(Ok((path, is_nested_archive))) => Ok(PreviewOutcome::Ready {
                        path,
                        is_nested_archive,
                    }),
                    Ok(Err(err)) => Ok(PreviewOutcome::Failed(ArchiveError::Io(err))),
                    Err(_) => Ok(PreviewOutcome::Failed(ArchiveError::Cancelled)),
                }
            },
            move |ctx, result| {
                lease.finish();
                match result {
                    Ok(PreviewOutcome::Ready {
                        path,
                        is_nested_archive: true,
                    }) => {
                        let loc = Location::Archive(ArchiveAddress::root(path));
                        let navigator = Navigator(ctx);
                        if new_tab {
                            navigator.new_tab(Some(loc));
                        } else {
                            navigator.open(loc);
                        }
                    }
                    Ok(PreviewOutcome::Ready {
                        path,
                        is_nested_archive: false,
                    }) => {
                        Lifecycle(ctx).open_file_with_policy(
                            path,
                            OpenMode::DefaultApplication,
                            RecentPolicy::Skip,
                        );
                    }
                    Ok(PreviewOutcome::Failed(
                        err @ (ArchiveError::PasswordRequired | ArchiveError::WrongPassword),
                    )) => {
                        let initial_error = if matches!(err, ArchiveError::WrongPassword) {
                            ctx.services()
                                .archives
                                .clear_password(&archive_path_for_retry);
                            Some(i18n::text_untracked("archive-password-wrong"))
                        } else {
                            None
                        };
                        let weak = ctx.downgrade();
                        let retry_path = archive_path_for_retry.clone();
                        ctx.archive_password_prompt(
                            &archive_path_for_retry,
                            initial_error,
                            move |response| {
                                let Some(password) = response else {
                                    return;
                                };
                                let Some(ctx) = weak.upgrade() else {
                                    return;
                                };
                                ctx.services().archives.set_password(&retry_path, password);
                                ArchivePreviewOps(&ctx)
                                    .preview_archive_file(row_for_retry.clone(), new_tab);
                            },
                        );
                    }
                    Ok(PreviewOutcome::Failed(ArchiveError::Cancelled)) => {}
                    Ok(PreviewOutcome::Failed(error)) => ctx.report_notice(error.to_string()),
                    Err(error) => ctx.report_notice(error),
                }
            },
        );
    }
}
