//! Parallel local recursive directory search with fuzzy/glob matching and bounded streaming.

mod engine;
mod model;

pub(crate) use engine::{coalesce_update, run_search};
pub(crate) use model::{SearchHit, SearchQuery, SearchStats, SearchUpdate};

#[cfg(test)]
mod tests;
