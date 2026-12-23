//! Layer 4 workspace file, transfer, archive, remote, device, tag, and picker operations.

mod archive;
mod archive_preview;
mod collections;
mod devices;
mod dispatch;
mod launch;
mod lifecycle;
mod local;
pub(in crate::pages::workspace) mod paste;
pub(in crate::pages::workspace) mod picker;
mod remote;
mod remote_transfer;
mod tags;
mod transfer_ui;

pub(in crate::pages::workspace) use archive::ArchiveOps;
pub(in crate::pages::workspace) use archive_preview::is_candidate_archive_name;
#[cfg(test)]
pub(in crate::pages::workspace) use archive_preview::{ArchiveOpenDecision, decide_archive_open};
pub(in crate::pages::workspace) use devices::{DeviceOps, PostUnlock};
pub(in crate::pages::workspace) use dispatch::Dispatch;
pub(in crate::pages::workspace) use lifecycle::Lifecycle;
pub(in crate::pages::workspace) use local::LocalOps;
pub(in crate::pages::workspace) use paste::{DropTargetDisposition, PasteOps, PasteRequest};
pub(in crate::pages::workspace) use picker::PickerOps;
pub(in crate::pages::workspace) use remote::RemoteOps;
pub(in crate::pages::workspace) use tags::TagOps;

#[cfg(test)]
mod tests;
