//! Headless driven verification and visual gallery scenarios for the Files workspace.

mod driven;
mod gallery;

pub(super) use driven::execute;
pub(super) use gallery::{execute_gallery, reexec_gallery_sandbox};
