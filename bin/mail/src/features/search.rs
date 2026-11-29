use anyhow::{Result, ensure};

pub(crate) use crate::entities::inbox::search::{Hit, Progress, Scope};
use crate::{entities::inbox::Store, shared::data::database_path};

pub(crate) fn find(
    query: &str,
    scope: &Scope,
    limit: usize,
    offset: usize,
    rebuild: bool,
    progress: impl FnMut(Progress) -> bool,
) -> Result<Vec<Hit>> {
    ensure!(
        !query.trim().is_empty() && !query.contains('\0'),
        "Enter a search phrase"
    );
    let mut store = Store::open(&database_path()?)?;
    if !store.index_search(scope, rebuild, progress)? {
        return Ok(Vec::new());
    }
    store.search(scope, query, limit, offset)
}
