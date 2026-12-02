//! Background directory size measurement for multi-item workspace details selection.

#[cfg(unix)]
use std::collections::HashSet;
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use ::walkdir::WalkDir;
use gds::i18n;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal, spawn_local};

use crate::entities::file::ui::{EntryPresentation, UNKNOWN_VALUE};
use crate::pages::workspace::state::context::Context;

const MULTI_DIR_ENTRY_LIMIT: usize = 200_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DirectoryMeasurement {
    Exact(u64),
    Partial {
        bytes: u64,
        capped: bool,
        skipped_errors: usize,
    },
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MultiDirSizeState {
    Loading,
    Measured(DirectoryMeasurement),
}

pub(super) struct MultiDirSizeJob {
    dirs: Vec<PathBuf>,
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
}

impl MultiDirSizeJob {
    pub(super) fn new() -> Self {
        Self {
            dirs: Vec::new(),
            generation: 0,
            cancel: None,
        }
    }

    pub(super) fn cancel_active(&mut self) {
        if let Some(flag) = self.cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.generation = self.generation.wrapping_add(1);
        self.dirs.clear();
    }

    pub(super) fn sync_measurement(
        job_slot: &Rc<RefCell<Self>>,
        ctx: &Context,
        local_dirs: Vec<PathBuf>,
        sig: RwSignal<MultiDirSizeState, LocalStorage>,
    ) {
        if job_slot.borrow().dirs == local_dirs {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let my_gen = {
            let mut job = job_slot.borrow_mut();
            if let Some(prev) = job.cancel.take() {
                prev.store(true, Ordering::Relaxed);
            }
            job.generation = job.generation.wrapping_add(1);
            job.dirs.clone_from(&local_dirs);
            job.cancel = Some(Arc::clone(&cancel));
            job.generation
        };
        let _ = sig.try_set(MultiDirSizeState::Loading);
        let cancel_for_task = Arc::clone(&cancel);
        let job_ref = Rc::clone(job_slot);
        let task = ctx
            .scope()
            .spawn_blocking_named("Calculate selected directory sizes", move || {
                measure_local_directories(&local_dirs, &cancel_for_task)
            });
        ctx.services().owner.with(|| {
            drop(spawn_local(async move {
                let outcome = task.await;
                if job_ref.borrow().generation != my_gen {
                    return;
                }
                let next_state = match outcome {
                    Ok(Some(measurement)) => MultiDirSizeState::Measured(measurement),
                    Ok(None) | Err(_) => {
                        MultiDirSizeState::Measured(DirectoryMeasurement::Unavailable)
                    }
                };
                let _ = sig.try_set(next_state);
            }));
        });
    }
}

pub(super) fn measure_local_directories(
    dirs: &[PathBuf],
    cancel: &AtomicBool,
) -> Option<DirectoryMeasurement> {
    let mut total = 0u64;
    let mut visited = 0usize;
    let mut succeeded_entries = 0usize;
    let mut skipped_errors = 0usize;
    #[cfg(unix)]
    let mut seen_hardlinks: HashSet<(u64, u64)> = HashSet::new();

    for root in dirs {
        for entry in WalkDir::new(root).follow_links(false) {
            if visited.is_multiple_of(64) && cancel.load(Ordering::Relaxed) {
                return None;
            }
            visited += 1;
            if visited > MULTI_DIR_ENTRY_LIMIT {
                return Some(DirectoryMeasurement::Partial {
                    bytes: total,
                    capped: true,
                    skipped_errors,
                });
            }
            let Ok(entry) = entry else {
                skipped_errors = skipped_errors.saturating_add(1);
                continue;
            };
            if !entry.file_type().is_file() {
                succeeded_entries = succeeded_entries.saturating_add(1);
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                skipped_errors = skipped_errors.saturating_add(1);
                continue;
            };
            succeeded_entries = succeeded_entries.saturating_add(1);
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt as _;
                if meta.nlink() > 1 && !seen_hardlinks.insert((meta.dev(), meta.ino())) {
                    continue;
                }
            }
            total = total.saturating_add(meta.len());
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    if skipped_errors > 0 && succeeded_entries == 0 {
        Some(DirectoryMeasurement::Unavailable)
    } else if skipped_errors > 0 {
        Some(DirectoryMeasurement::Partial {
            bytes: total,
            capped: false,
            skipped_errors,
        })
    } else {
        Some(DirectoryMeasurement::Exact(total))
    }
}

pub(super) fn format_multi_dir_size(
    state: MultiDirSizeState,
    file_bytes: u64,
    has_unsized_non_local: bool,
) -> String {
    match state {
        MultiDirSizeState::Loading => i18n::text("details-calculating"),
        MultiDirSizeState::Measured(DirectoryMeasurement::Exact(bytes)) => {
            let sum = file_bytes.saturating_add(bytes);
            let formatted = EntryPresentation::format_size(sum);
            if has_unsized_non_local {
                format!("≥ {formatted}")
            } else {
                formatted
            }
        }
        MultiDirSizeState::Measured(DirectoryMeasurement::Partial { bytes, .. }) => {
            let sum = file_bytes.saturating_add(bytes);
            format!("≥ {}", EntryPresentation::format_size(sum))
        }
        MultiDirSizeState::Measured(DirectoryMeasurement::Unavailable) => {
            if file_bytes > 0 {
                format!("≥ {}", EntryPresentation::format_size(file_bytes))
            } else {
                UNKNOWN_VALUE.to_owned()
            }
        }
    }
}
