//! Driven E2E and real-GPU visual gallery harness for headless/offscreen workspace verification.

mod a11y;
mod capture;
mod driver;
mod scenarios;

use std::process::ExitCode;

use crate::features::file_operations::PreviewSession;

/// Re-execs gallery mode inside an isolated temporary `HOME`/`XDG_*` sandbox before creating
/// process-wide services, returning `Ok(true)` when the child run already completed.
///
/// # Errors
/// Reports failures creating the sandbox directory or running the child process.
pub(crate) fn reexec_gallery_sandbox() -> anyhow::Result<bool> {
    scenarios::reexec_gallery_sandbox()
}

pub(crate) fn run(
    mode: &str,
    mount: impl FnOnce() -> gds::app::Gds + 'static,
    previews: PreviewSession,
) -> ExitCode {
    let outcome = match mode {
        "gallery" => scenarios::execute_gallery(mount, previews),
        _ => scenarios::execute(mount, previews),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Files E2E {mode} runner failed: {error:#}");
            ExitCode::FAILURE
        }
    }
}
