//! Offscreen frame capture adapters for headless Files E2E runs, delegating to
//! `gds::e2e::capture`.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use anyhow::Result;
use gds::e2e::capture::{FallbackMode, RendererFactory};

pub(super) use gds::e2e::capture::{CaptureRegistry, CaptureState};

use super::a11y::SemanticStore;

pub(super) fn renderer_factory(registry: CaptureRegistry) -> RendererFactory {
    gds::e2e::capture::renderer_factory(registry, "Files E2E", FallbackMode::Software)
}

pub(super) fn write_snapshot_files(
    name: &str,
    semantic: &SemanticStore,
    capture: &Rc<RefCell<CaptureState>>,
    artifacts: &Path,
) -> Result<()> {
    gds::e2e::capture::write_snapshot_files(name, semantic.as_shared(), capture, artifacts)
}
