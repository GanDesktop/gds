//! Shared asynchronous inspection cache for file previews and details.

mod cache;
mod queue;
#[cfg(test)]
mod tests;
mod worker;

use std::sync::Arc;
use std::time::Duration;

use zgui_image::ImageBytes;

use crate::service::file_inspection::Metadata;

pub use cache::{Cache, Subscription};

pub const DEFAULT_CACHE_ENTRIES: usize = 256;
pub const DEFAULT_CACHE_MIB: usize = 128;
pub const DEFAULT_WORKERS: usize = 2;

const MAX_TRANSIENT_RETRIES: u8 = 1;
const TRANSIENT_RETRY_COOLDOWN: Duration = Duration::from_secs(30);
const COMPACT_MIN_LEN: usize = 64;
const COMPACT_FACTOR: usize = 4;

/// Configurable cache bounds and worker options for [`Cache`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Options {
    pub capacity: usize,
    pub byte_budget: usize,
    pub workers: usize,
    pub inspection: crate::service::file_inspection::Options,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            capacity: DEFAULT_CACHE_ENTRIES,
            byte_budget: DEFAULT_CACHE_MIB * 1024 * 1024,
            workers: DEFAULT_WORKERS,
            inspection: crate::service::file_inspection::Options::default(),
        }
    }
}

/// Asynchronous lookup state for file metadata or thumbnail previews.
#[derive(Clone, Default)]
pub enum State<T> {
    #[default]
    NotRequested,
    Loading,
    Ready(Arc<T>),
    Unavailable,
    TooLarge,
    Failed(Arc<str>),
}

/// Cached inspection snapshot for one file source.
#[derive(Clone, Default)]
pub struct Snapshot {
    pub metadata: State<Metadata>,
    pub thumbnail: State<ImageBytes>,
}
