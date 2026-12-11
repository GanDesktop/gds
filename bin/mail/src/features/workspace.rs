pub(crate) use crate::entities::workspace::{Change, Layout, Mode, Notice, Notices, Timing};
use crate::{
    entities::{inbox::listing::Order, workspace::Store},
    shared::data::data_dir,
};
use anyhow::Result;
pub(crate) mod display;
fn store() -> Result<Store> {
    Store::open(&data_dir()?)
}
pub(crate) fn layout() -> Result<Layout> {
    store()?.layout()
}
pub(crate) fn update(c: Change) -> Result<Layout> {
    store()?.update(c)
}
pub(crate) fn notices(key: &str) -> Result<Notices> {
    store()?.notices(key)
}
pub(crate) fn set_notice(key: &str, kind: Notice, on: bool) -> Result<Notices> {
    store()?.set_notice(key, kind, on)
}
pub(crate) fn order(key: &str, folder: &str) -> Result<Order> {
    store()?.order(key, folder)
}
pub(crate) fn set_order(key: &str, folder: &str, sort: Order) -> Result<()> {
    store()?.set_order(key, folder, sort)
}

pub(crate) fn allows(key: &str, kind: Notice) -> bool {
    notices(key).is_ok_and(|v| v.allows(kind))
}

pub(crate) fn clear_account(key: &str) -> Result<()> {
    let dir = data_dir()?;
    if dir.join("workspace.sqlite3").exists() {
        Store::open(&dir)?.clear_account(key)?;
    }
    Ok(())
}
