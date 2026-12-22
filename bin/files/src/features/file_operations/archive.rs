//! Archive naming, smart extraction planning, extraction jobs, and archive creation jobs.

pub(crate) mod create;
pub(crate) mod extract;
pub(crate) mod naming;

#[cfg(test)]
mod tests;

pub(crate) use create::{CreateOutcome, CreateRequest, run_create};
#[cfg(test)]
pub(crate) use extract::run_extract;
pub(crate) use extract::{
    ArchiveConflictPrompt, ExtractDestination, ExtractOutcome, ExtractRequest, ExtractScope,
    run_extract_interactive,
};
#[cfg(test)]
pub(crate) use naming::{archive_stem, plan_extract_here, unique_child_path};
pub(crate) use naming::{default_archive_name, unique_archive_destination};
