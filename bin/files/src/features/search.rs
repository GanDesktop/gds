//! Parallel local recursive directory search with fuzzy/glob matching and bounded streaming.

mod engine;
mod model;
mod tree;

pub(crate) use engine::{coalesce_update, run_search};
pub(crate) use model::{SearchHit, SearchQuery, SearchStats, SearchUpdate};
pub(crate) use tree::{SearchTreeKind, build_tree};

#[cfg(test)]
mod tests;
