//! Pure data model for recursive local directory search queries, hits, and streamed updates.

use std::path::PathBuf;

use crate::entities::file::directory;

/// Default maximum matched hits kept per recursive search before truncating.
pub(crate) const DEFAULT_MAX_RESULTS: usize = 5_000;

/// Default maximum directory nesting depth below the search root.
pub(crate) const DEFAULT_MAX_DEPTH: usize = 32;

/// Parameters controlling a local recursive search run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SearchQuery {
    pub root: PathBuf,
    pub text: String,
    pub include_hidden: bool,
    pub respect_gitignore: bool,
    pub max_results: usize,
    pub max_depth: Option<usize>,
}

impl SearchQuery {
    pub(crate) fn new(root: PathBuf, text: impl Into<String>) -> Self {
        Self {
            root,
            text: text.into(),
            include_hidden: false,
            respect_gitignore: false,
            max_results: DEFAULT_MAX_RESULTS,
            max_depth: Some(DEFAULT_MAX_DEPTH),
        }
    }
}

/// One matched entry discovered during recursive traversal.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SearchHit {
    pub entry: directory::Entry,
    /// Parent directory relative to [`SearchQuery::root`] using `/` separators.
    /// Empty when the matched entry is a direct child of the search root.
    pub relative_parent: String,
    /// Relevance score where higher values rank earlier.
    pub score: u32,
}

/// Progress counters reported alongside partial and final search results.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SearchStats {
    pub scanned: usize,
    pub matched: usize,
    pub truncated: bool,
}

/// Streamed updates emitted from the background recursive search worker.
#[derive(Clone, Debug)]
pub(crate) enum SearchUpdate {
    Partial {
        hits: Vec<SearchHit>,
        stats: SearchStats,
    },
    Done {
        hits: Vec<SearchHit>,
        stats: SearchStats,
    },
    Failed(String),
}
