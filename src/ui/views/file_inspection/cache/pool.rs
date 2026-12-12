//! In-flight worker job registry, generation tracking, and task-scope ownership.

use std::collections::HashMap;
use std::path::Path;

use tokio_util::sync::CancellationToken;
use zgui::reactive::{Owner, Task};

use crate::service::file_inspection::{Request, Source};
use crate::service::task_manager::{Owner as TaskOwner, Scope};

use super::super::queue::is_metadata_only;

const TASK_SCOPE_NAME: &str = "File previews";

struct RunningJob {
    id: u64,
    request: Request,
    cancel: CancellationToken,
}

/// Available worker capacity for the next pending dispatch.
pub(super) enum DispatchSlot {
    Any,
    MetadataOnly,
    Full,
}

/// Policy for replacing the pool's task-manager child owner on reset.
#[derive(Clone, Copy)]
pub(super) enum OwnerReset {
    Recreate,
    Drop,
}

/// Execution metadata for a newly registered in-flight job.
pub(super) struct StartedJob {
    pub(super) run_id: u64,
    pub(super) cancel: CancellationToken,
    pub(super) scope: Scope,
    pub(super) owner: Option<Owner>,
    pub(super) generation: u64,
}

/// Drained UI tasks and previous task-manager owner to tear down outside the `RefCell` borrow.
#[must_use]
pub(super) struct PoolTeardown {
    tasks: Vec<Task>,
    previous_owner: Option<TaskOwner>,
}

impl PoolTeardown {
    pub(super) fn finish(self) {
        for task in self.tasks {
            task.cancel();
        }
        drop(self.previous_owner);
    }
}

/// Coordinates active worker jobs, their 1:1 UI [`Task`] handles, monotonic generations,
/// and task-manager scope ownership.
pub(super) struct RunningPool {
    jobs: HashMap<Source, RunningJob>,
    tasks: HashMap<Source, Task>,
    next_run_id: u64,
    generation: u64,
    parent_scope: Scope,
    task_owner: Option<TaskOwner>,
    owner: Option<Owner>,
}

impl RunningPool {
    pub(super) fn new(scope: Scope, owner: Option<Owner>) -> Self {
        let task_owner = Some(scope.named_child(TASK_SCOPE_NAME));
        Self {
            jobs: HashMap::new(),
            tasks: HashMap::new(),
            next_run_id: 0,
            generation: 0,
            parent_scope: scope,
            task_owner,
            owner,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.jobs.len()
    }

    pub(super) fn is_running(&self, source: &Source) -> bool {
        self.jobs.contains_key(source)
    }

    pub(super) fn is_generation(&self, generation: u64) -> bool {
        self.generation == generation
    }

    pub(super) fn available_slot(&self, workers: usize) -> DispatchSlot {
        if self.jobs.len() < workers {
            DispatchSlot::Any
        } else if !self.jobs.values().any(|job| is_metadata_only(job.request)) {
            // Reserve one fast header-probe slot for pure metadata inspection so the
            // Details panel stays responsive even when external thumbnailers saturate
            // all preview workers.
            DispatchSlot::MetadataOnly
        } else {
            DispatchSlot::Full
        }
    }

    fn worker_scope(&mut self) -> Scope {
        let task_owner = self
            .task_owner
            .get_or_insert_with(|| self.parent_scope.named_child(TASK_SCOPE_NAME));
        (**task_owner).clone()
    }

    pub(super) fn start_job(&mut self, source: Source, request: Request) -> StartedJob {
        let scope = self.worker_scope();
        let run_id = self.next_run_id;
        self.next_run_id = self.next_run_id.wrapping_add(1);
        let cancel = scope.token().child_token();
        self.jobs.insert(
            source,
            RunningJob {
                id: run_id,
                request,
                cancel: cancel.clone(),
            },
        );
        StartedJob {
            run_id,
            cancel,
            scope,
            owner: self.owner.clone(),
            generation: self.generation,
        }
    }

    /// Associates a newly spawned UI [`Task`] with its still-current running job.
    ///
    /// Returns any displaced or already-stale task so the caller can drop it outside the
    /// `RefCell` borrow.
    #[must_use]
    pub(super) fn attach_task(&mut self, source: Source, run_id: u64, task: Task) -> Option<Task> {
        if self.jobs.get(&source).is_some_and(|job| job.id == run_id) {
            self.tasks.insert(source, task)
        } else {
            Some(task)
        }
    }

    /// Removes the running job and its paired UI task if `(source, run_id)` is still current.
    ///
    /// Returns `true` when the job matched `run_id` and was removed.
    pub(super) fn finish(&mut self, source: &Source, run_id: u64) -> bool {
        if !self.jobs.get(source).is_some_and(|job| job.id == run_id) {
            return false;
        }
        self.jobs.remove(source);
        let removed_task = self.tasks.remove(source);
        drop(removed_task);
        true
    }

    /// Returns a cancellation token for `source` if a thumbnail-only job is currently running.
    ///
    /// The running slot stays occupied until the worker finishes reaping its child process so
    /// rapid scrolling never over-spawns external helpers.
    pub(super) fn thumbnail_only_cancel_token(&self, source: &Source) -> Option<CancellationToken> {
        self.jobs
            .get(source)
            .filter(|job| !job.request.metadata())
            .map(|job| job.cancel.clone())
    }

    /// Cancels and removes all running jobs matching `path`, returning their UI [`Task`] handles
    /// to cancel outside the `RefCell` borrow.
    #[must_use]
    pub(super) fn cancel_path(&mut self, path: &Path) -> Vec<Task> {
        let running_keys: Vec<Source> = self
            .jobs
            .keys()
            .filter(|key| key.path == path)
            .cloned()
            .collect();
        let mut tasks = Vec::with_capacity(running_keys.len());
        for key in running_keys {
            if let Some(job) = self.jobs.remove(&key) {
                job.cancel.cancel();
            }
            if let Some(task) = self.tasks.remove(&key) {
                tasks.push(task);
            }
        }
        tasks
    }

    /// Cancels all active jobs, bumps the generation counter, and drains active tasks/owners.
    pub(super) fn reset(&mut self, owner_reset: OwnerReset) -> PoolTeardown {
        self.generation = self.generation.saturating_add(1);
        for (_, job) in self.jobs.drain() {
            job.cancel.cancel();
        }
        let tasks: Vec<Task> = self.tasks.drain().map(|(_, task)| task).collect();
        let next_owner = match owner_reset {
            OwnerReset::Recreate => Some(self.parent_scope.named_child(TASK_SCOPE_NAME)),
            OwnerReset::Drop => None,
        };
        let previous_owner = std::mem::replace(&mut self.task_owner, next_owner);
        PoolTeardown {
            tasks,
            previous_owner,
        }
    }
}
