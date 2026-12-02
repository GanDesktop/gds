//! E2E startup entrypoints (`driven` and `gallery` modes) behind the `files-e2e` feature.

use std::{process::ExitCode, rc::Rc};

use gds::{app::Gds, service::logs};

use super::FilesProcess;

/// Checks `GDS_E2E_MODE` and, when set to a headless E2E mode (`driven` or `gallery`), runs the
/// E2E harness instead of normal desktop startup.
pub(super) fn try_run() -> Option<ExitCode> {
    let mode = std::env::var("GDS_E2E_MODE").ok()?;
    let gallery = match mode.as_str() {
        "driven" => false,
        "gallery" => true,
        _ => return None,
    };
    Some(run(&mode, gallery).unwrap_or_else(|error| {
        eprintln!("Files E2E {mode} startup failed: {error:#}");
        ExitCode::FAILURE
    }))
}

fn run(mode: &str, gallery: bool) -> anyhow::Result<ExitCode> {
    if gallery && crate::pages::workspace::e2e::reexec_gallery_sandbox()? {
        return Ok(ExitCode::SUCCESS);
    }
    let logs = if gallery {
        logs::init_tracing("info,gds=debug,gds_files=debug", true)?
    } else {
        None
    };
    let process = Rc::new(FilesProcess::new(gallery, logs)?);
    process.run_scoped(|process| drive(mode, process))
}

fn drive(mode: &str, process: &Rc<FilesProcess>) -> anyhow::Result<ExitCode> {
    let scope = process.common.supervisor.scope();
    process.common.supervisor.block_on_named(
        "Load initial MIME database",
        process.mime.load_initial(&scope),
    )??;
    process.log_resources();
    let ui = process.clone();
    Ok(crate::pages::workspace::e2e::run(
        mode,
        move || install_gds(&ui),
        process.previews.clone(),
    ))
}

fn install_gds(process: &FilesProcess) -> Gds {
    let app = process.common.install_gds();
    process.mime.install(&app);
    app
}
