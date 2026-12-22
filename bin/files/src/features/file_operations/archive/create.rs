//! Async archive creation job orchestration wrapping `gds::service::archive`.

use std::{fmt, path::PathBuf};

use gds::service::{
    archive::{CreateOptions, CreateReport, Error as ArchiveError, Progress, create_archive},
    task_manager::Scope,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

/// Full specification of an archive creation job.
#[derive(Clone)]
pub(crate) struct CreateRequest {
    pub sources: Vec<PathBuf>,
    pub destination: PathBuf,
    pub options: CreateOptions,
}

impl fmt::Debug for CreateRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateRequest")
            .field("sources", &self.sources)
            .field("destination", &self.destination)
            .field("options", &self.options)
            .finish()
    }
}

/// Mutually exclusive result of [`run_create`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CreateOutcome {
    Completed(CreateReport),
    Cancelled,
    Failed(String),
}

/// Validates inputs, ensures the destination parent directory exists, and runs atomic archive
/// creation on `scope`'s blocking pool with forwarded cancellation and progress updates.
pub(crate) async fn run_create(
    scope: Scope,
    request: CreateRequest,
    cancel: CancellationToken,
    progress: watch::Sender<Progress>,
) -> CreateOutcome {
    if cancel.is_cancelled() {
        return CreateOutcome::Cancelled;
    }
    if request.sources.is_empty() {
        return CreateOutcome::Failed("no sources selected for archive creation".to_owned());
    }

    let task = scope.spawn_blocking_named("Create archive", move || {
        if cancel.is_cancelled() {
            return CreateOutcome::Cancelled;
        }
        match create_archive(
            &request.sources,
            &request.destination,
            &request.options,
            &cancel,
            Some(&progress),
        ) {
            Ok(report) => CreateOutcome::Completed(report),
            Err(ArchiveError::Cancelled) => CreateOutcome::Cancelled,
            Err(err) => CreateOutcome::Failed(err.to_string()),
        }
    });

    match task.await {
        Ok(outcome) => outcome,
        Err(err) => CreateOutcome::Failed(err.to_string()),
    }
}
