//! Async extraction job orchestration wrapping `gds::service::archive`.

use std::{
    collections::HashSet,
    fmt, fs,
    path::{Component, Path, PathBuf},
};

use gds::service::{
    archive::{
        ArchiveCache, ArchivePath, ConflictPolicy, Error as ArchiveError, ExtractOptions, Progress,
        extract_all, extract_entries,
    },
    task_manager::Scope,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::naming::plan_extract_here;

/// Selection scope for an extraction request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ExtractScope {
    All,
    Selected {
        entries: Vec<ArchivePath>,
        strip_prefix: Option<ArchivePath>,
    },
}

/// Destination mode for an extraction request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ExtractDestination {
    Here,
    Directory(PathBuf),
}

/// Full specification of an archive extraction job.
#[derive(Clone)]
pub(crate) struct ExtractRequest {
    pub archive_path: PathBuf,
    pub scope: ExtractScope,
    pub destination: ExtractDestination,
    pub password: Option<String>,
    pub conflict: ConflictPolicy,
}

impl fmt::Debug for ExtractRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtractRequest")
            .field("archive_path", &self.archive_path)
            .field("scope", &self.scope)
            .field("destination", &self.destination)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("conflict", &self.conflict)
            .finish()
    }
}

/// Summary returned when an extraction job finishes cleanly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExtractCompleted {
    pub destination_dir: PathBuf,
    pub created_subfolder: bool,
    pub extracted: Vec<PathBuf>,
    pub skipped: Vec<ArchivePath>,
    pub reveal_paths: Vec<PathBuf>,
}

/// Mutually exclusive result of [`run_extract`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ExtractOutcome {
    Completed(ExtractCompleted),
    PasswordRequired,
    WrongPassword,
    Cancelled,
    Failed(String),
}

struct PreparedDestination {
    destination_dir: PathBuf,
    created_subfolder: bool,
}

/// Runs an archive extraction job on `scope`'s blocking pool with smart "Extract Here"
/// planning, password resolution via `cache`, empty auto-subfolder cleanup on failure or
/// cancellation, and top-level `reveal_paths` computation for UI highlighting.
pub(crate) async fn run_extract(
    scope: Scope,
    cache: ArchiveCache,
    request: ExtractRequest,
    cancel: CancellationToken,
    progress: watch::Sender<Progress>,
) -> ExtractOutcome {
    if cancel.is_cancelled() {
        return ExtractOutcome::Cancelled;
    }

    let password = request
        .password
        .filter(|p| !p.is_empty())
        .or_else(|| cache.password(&request.archive_path));

    if let ExtractScope::Selected { entries, .. } = &request.scope
        && entries.is_empty()
    {
        return handle_empty_selection(scope, request.archive_path, request.destination, cancel)
            .await;
    }

    let prepared = match prepare_destination(
        &scope,
        cache,
        request.archive_path.clone(),
        request.destination,
        password.clone(),
        cancel.clone(),
    )
    .await
    {
        Ok(prepared) => prepared,
        Err(outcome) => return outcome,
    };

    let archive_path = request.archive_path;
    let extract_scope = request.scope;
    let conflict = request.conflict;
    let destination_dir = prepared.destination_dir;
    let created_subfolder = prepared.created_subfolder;

    let task = scope.spawn_blocking_named("Extract archive", move || {
        let (entries_filter, strip_prefix) = match extract_scope {
            ExtractScope::All => (None, None),
            ExtractScope::Selected {
                entries,
                strip_prefix,
            } => (Some(entries), strip_prefix),
        };
        let options = ExtractOptions {
            password,
            strip_prefix,
            conflict,
            ..ExtractOptions::default()
        };
        let result = match entries_filter {
            None => extract_all(
                &archive_path,
                &destination_dir,
                &options,
                &cancel,
                Some(&progress),
            ),
            Some(entries) => extract_entries(
                &archive_path,
                &entries,
                &destination_dir,
                &options,
                &cancel,
                Some(&progress),
            ),
        };

        match result {
            Ok(report) if report.cancelled => {
                cleanup_empty_subfolder(&destination_dir, created_subfolder);
                ExtractOutcome::Cancelled
            }
            Ok(report) => {
                let reveal_paths =
                    compute_reveal_paths(&destination_dir, created_subfolder, &report.extracted);
                ExtractOutcome::Completed(ExtractCompleted {
                    destination_dir,
                    created_subfolder,
                    extracted: report.extracted,
                    skipped: report.skipped,
                    reveal_paths,
                })
            }
            Err(err) => {
                cleanup_empty_subfolder(&destination_dir, created_subfolder);
                map_archive_error(err)
            }
        }
    });

    match task.await {
        Ok(outcome) => outcome,
        Err(err) => ExtractOutcome::Failed(err.to_string()),
    }
}

async fn handle_empty_selection(
    scope: Scope,
    archive_path: PathBuf,
    destination: ExtractDestination,
    cancel: CancellationToken,
) -> ExtractOutcome {
    let task = scope.spawn_blocking_named("Validate extraction destination", move || {
        if cancel.is_cancelled() {
            return ExtractOutcome::Cancelled;
        }
        let target_dir = match destination {
            ExtractDestination::Here => archive_parent_dir(&archive_path),
            ExtractDestination::Directory(dir) => dir,
        };
        if let Err(outcome) = ensure_existing_dir(&target_dir) {
            return outcome;
        }
        ExtractOutcome::Completed(ExtractCompleted {
            destination_dir: target_dir,
            created_subfolder: false,
            extracted: Vec::new(),
            skipped: Vec::new(),
            reveal_paths: Vec::new(),
        })
    });
    match task.await {
        Ok(outcome) => outcome,
        Err(err) => ExtractOutcome::Failed(err.to_string()),
    }
}

async fn prepare_destination(
    scope: &Scope,
    cache: ArchiveCache,
    archive_path: PathBuf,
    destination: ExtractDestination,
    password: Option<String>,
    cancel: CancellationToken,
) -> Result<PreparedDestination, ExtractOutcome> {
    let task = scope.spawn_blocking_named("Plan archive extraction", move || match destination {
        ExtractDestination::Here => {
            let parent_dir = archive_parent_dir(&archive_path);
            ensure_existing_dir(&parent_dir)?;
            let index = cache
                .open_index(&archive_path, password.as_deref(), &cancel)
                .map_err(map_archive_error)?;
            let plan = plan_extract_here(&index, &parent_dir);
            if plan.create_subfolder {
                fs::create_dir(&plan.target_dir).map_err(|err| {
                    ExtractOutcome::Failed(format!(
                        "cannot create extraction folder {}: {err}",
                        plan.target_dir.display()
                    ))
                })?;
                if cancel.is_cancelled() {
                    cleanup_empty_subfolder(&plan.target_dir, true);
                    return Err(ExtractOutcome::Cancelled);
                }
            }
            Ok(PreparedDestination {
                destination_dir: plan.target_dir,
                created_subfolder: plan.create_subfolder,
            })
        }
        ExtractDestination::Directory(dir) => {
            ensure_existing_dir(&dir)?;
            if cancel.is_cancelled() {
                return Err(ExtractOutcome::Cancelled);
            }
            Ok(PreparedDestination {
                destination_dir: dir,
                created_subfolder: false,
            })
        }
    });

    match task.await {
        Ok(res) => res,
        Err(err) => Err(ExtractOutcome::Failed(err.to_string())),
    }
}

fn archive_parent_dir(archive_path: &Path) -> PathBuf {
    match archive_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

fn ensure_existing_dir(dir: &Path) -> Result<(), ExtractOutcome> {
    let meta = fs::metadata(dir).map_err(|err| {
        ExtractOutcome::Failed(format!(
            "destination directory {} is not accessible: {err}",
            dir.display()
        ))
    })?;
    if !meta.is_dir() {
        return Err(ExtractOutcome::Failed(format!(
            "destination is not a directory: {}",
            dir.display()
        )));
    }
    Ok(())
}

/// Removes `destination_dir` only if this job created it and it is still empty, guaranteeing
/// partial outputs are never deleted.
fn cleanup_empty_subfolder(destination_dir: &Path, created_subfolder: bool) {
    if created_subfolder {
        let _ = fs::remove_dir(destination_dir);
    }
}

fn compute_reveal_paths(
    destination_dir: &Path,
    created_subfolder: bool,
    extracted: &[PathBuf],
) -> Vec<PathBuf> {
    if created_subfolder {
        return vec![destination_dir.to_path_buf()];
    }
    let mut seen = HashSet::new();
    let mut reveal = Vec::new();
    for path in extracted {
        let Ok(rel) = path.strip_prefix(destination_dir) else {
            continue;
        };
        if let Some(Component::Normal(first)) = rel.components().next() {
            let child = destination_dir.join(first);
            if seen.insert(child.clone()) {
                reveal.push(child);
            }
        }
    }
    reveal
}

fn map_archive_error(err: ArchiveError) -> ExtractOutcome {
    match err {
        ArchiveError::PasswordRequired => ExtractOutcome::PasswordRequired,
        ArchiveError::WrongPassword => ExtractOutcome::WrongPassword,
        ArchiveError::Cancelled => ExtractOutcome::Cancelled,
        other => ExtractOutcome::Failed(other.to_string()),
    }
}
