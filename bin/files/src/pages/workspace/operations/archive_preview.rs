//! Open-with default dispatch and read-only single-file / nested-archive preview extraction.

use std::{
    ffi::OsStr,
    future::Future,
    io,
    path::{Path, PathBuf},
};

use gds::service::{
    archive::{self, ArchiveAddress, ArchiveFormat, ArchivePath, EntryKind, Error as ArchiveError},
    desktop::{OpenMode, mime_apps},
    task_manager::{self, Scope},
};
use tokio_util::sync::CancellationToken;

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
    features::file_operations::{PreviewDirGuard, PreviewSession},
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

pub(in crate::pages::workspace) fn is_candidate_archive_name(path: &std::path::Path) -> bool {
    path.file_name()
        .and_then(archive::detect_format_from_name)
        .is_some()
}

pub(super) enum PreviewStage<E> {
    Ready(PathBuf),
    Cancelled,
    Failed(E),
}

pub(super) enum StagedPreview<T, E> {
    Ready(T),
    Cancelled,
    Io(io::Error),
    TaskFailed(task_manager::Error),
    Failed(E),
}

pub(super) struct PreviewStageLabels {
    pub(super) subdir: Option<&'static str>,
    pub(super) allocate: &'static str,
    pub(super) seal: &'static str,
}

/// Allocate a private preview directory guarded by [`PreviewDirGuard`], run `stage` to populate a
/// single file inside it, clean up immediately on cancellation or failure, and seal/register the
/// resulting read-only preview file on a blocking worker.
pub(super) async fn stage_and_seal_preview<T, E, StageFut>(
    scope: Scope,
    previews: PreviewSession,
    cancel: CancellationToken,
    labels: PreviewStageLabels,
    stage: impl FnOnce(PathBuf) -> StageFut,
    on_sealed: impl FnOnce(PathBuf) -> T + Send + 'static,
) -> StagedPreview<T, E>
where
    T: Send + 'static,
    StageFut: Future<Output = PreviewStage<E>>,
{
    if cancel.is_cancelled() {
        return StagedPreview::Cancelled;
    }
    let subdir = labels.subdir;
    let allocated = match scope
        .spawn_blocking_named(labels.allocate, move || {
            let store = match subdir {
                Some(name) => previews.store_named(name)?,
                None => previews.store()?,
            };
            store.allocate()
        })
        .await
    {
        Ok(Ok(dir)) => dir,
        Ok(Err(err)) => return StagedPreview::Io(err),
        Err(err) => return StagedPreview::TaskFailed(err),
    };
    let mut guard = PreviewDirGuard::new(scope.clone(), allocated);
    if cancel.is_cancelled() {
        guard.cleanup_now().await;
        return StagedPreview::Cancelled;
    }
    let Some(dir_path) = guard.path().map(Path::to_path_buf) else {
        return StagedPreview::Cancelled;
    };
    let dest_file = match stage(dir_path).await {
        PreviewStage::Ready(file) => file,
        PreviewStage::Cancelled => {
            guard.cleanup_now().await;
            return StagedPreview::Cancelled;
        }
        PreviewStage::Failed(err) => {
            guard.cleanup_now().await;
            return StagedPreview::Failed(err);
        }
    };
    if cancel.is_cancelled() {
        guard.cleanup_now().await;
        return StagedPreview::Cancelled;
    }
    let Some(dir) = guard.take() else {
        return StagedPreview::Cancelled;
    };
    match scope
        .spawn_blocking_named(labels.seal, move || {
            let sealed_path = dir.seal_and_register(&dest_file)?;
            Ok::<_, io::Error>(on_sealed(sealed_path))
        })
        .await
    {
        Ok(Ok(output)) => StagedPreview::Ready(output),
        Ok(Err(err)) => StagedPreview::Io(err),
        Err(err) => StagedPreview::TaskFailed(err),
    }
}

enum PreviewOutcome {
    Ready {
        path: PathBuf,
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
                    .unwrap_or_else(|| format.canonical_mime().to_owned());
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
                let extract_scope = scope.clone();
                let extract_cancel = cancel.clone();
                let staged = stage_and_seal_preview(
                    scope,
                    previews,
                    cancel,
                    PreviewStageLabels {
                        subdir: Some("archive-preview"),
                        allocate: "Allocate archive preview dir",
                        seal: "Seal archive preview",
                    },
                    move |dir_path| async move {
                        let dest_file = dir_path.join(OsStr::new(&file_name));
                        let extract_dest = dest_file.clone();
                        match extract_scope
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
                            .await
                        {
                            Ok(Ok(_bytes)) => PreviewStage::Ready(dest_file),
                            Ok(Err(err)) => PreviewStage::Failed(err),
                            Err(_) => PreviewStage::Cancelled,
                        }
                    },
                    |sealed_path| {
                        let is_nested_archive = archive::detect_format(&sealed_path)
                            .ok()
                            .flatten()
                            .is_some();
                        (sealed_path, is_nested_archive)
                    },
                )
                .await;

                match staged {
                    StagedPreview::Ready((path, is_nested_archive)) => Ok(PreviewOutcome::Ready {
                        path,
                        is_nested_archive,
                    }),
                    StagedPreview::Cancelled | StagedPreview::TaskFailed(_) => {
                        Ok(PreviewOutcome::Failed(ArchiveError::Cancelled))
                    }
                    StagedPreview::Io(err) => Ok(PreviewOutcome::Failed(ArchiveError::Io(err))),
                    StagedPreview::Failed(err) => Ok(PreviewOutcome::Failed(err)),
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
