use super::{Account, actions::flush_locked, cache::account_lock};
pub(crate) use crate::entities::inbox::rules::{Applied, Definition, Effect, Preview, Rule, Run};
use crate::{entities::inbox::Store, shared::data::database_path};
use anyhow::Result;

fn local<T>(account: &Account, f: impl FnOnce(&mut Store, &str) -> Result<T>) -> Result<T> {
    let key = account.incoming_key()?;
    let path = database_path()?;
    f(&mut Store::open(&path)?, &key)
}
pub(crate) fn list(a: &Account) -> Result<Vec<Rule>> {
    local(a, |s, k| s.rules(k))
}
pub(crate) fn save(a: &Account, id: Option<&str>, d: Definition, enabled: bool) -> Result<Rule> {
    local(a, |s, k| s.save_rule(k, id, d, enabled))
}
pub(crate) fn delete(a: &Account, id: &str) -> Result<()> {
    local(a, |s, k| s.delete_rule(k, id))
}
pub(crate) fn position(a: &Account, id: &str, n: usize) -> Result<()> {
    local(a, |s, k| s.position_rule(k, id, n))
}
pub(crate) fn preview(a: &Account, folder: &str) -> Result<Preview> {
    local(a, |s, k| s.preview_rules(k, folder))
}
pub(crate) fn history(a: &Account) -> Result<Vec<Run>> {
    local(a, |s, k| s.rule_runs(k))
}
pub(crate) fn apply(a: &Account, id: &str, online: bool) -> Result<Applied> {
    let key = a.incoming_key()?;
    let path = database_path()?;
    let _lock = account_lock(&path, &key)?;
    let mut store = Store::open(&path)?;
    let applied = store.apply_rules(&key, id)?;
    if online && store.has_pending_rules(&key)? {
        flush_locked(super::ReadJob::foreground(a), &key, &mut store, None)?;
    }
    Ok(applied)
}
