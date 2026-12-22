//! Runtime capabilities consumed by application code and UI adapters.
#[cfg(feature = "archive")]
pub mod archive;
#[cfg(feature = "system-fonts")]
pub mod fonts;
#[cfg(feature = "desktop")]
mod window_id;
#[cfg(feature = "desktop")]
pub use window_id::{ParentWindow, ParseParentWindowError};
#[cfg(feature = "context-actions")]
pub mod context_actions;
#[cfg(any(
    feature = "desktop",
    feature = "desktop-protocol",
    feature = "file-uri",
    feature = "watch"
))]
pub mod desktop;
#[cfg(feature = "file-inspection")]
pub mod file_inspection;
#[cfg(feature = "file-tags")]
pub mod file_tags;
#[cfg(feature = "image-engine")]
pub mod image;
#[cfg(feature = "logs")]
pub mod logs;
#[cfg(feature = "plugins-js")]
pub mod plugins_js;
#[cfg(feature = "remote")]
pub mod remote;
#[cfg(feature = "storage")]
pub mod storage;
#[cfg(any(feature = "file-inspection", feature = "image-engine"))]
pub(crate) mod svg;
#[cfg(feature = "task-manager")]
pub mod task_manager;
#[cfg(feature = "terminal")]
pub mod terminal;
#[cfg(any(
    feature = "appearance",
    feature = "desktop",
    feature = "file-inspection"
))]
pub mod xdg;
