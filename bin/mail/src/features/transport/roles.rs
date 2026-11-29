//! Resolve the same per-account special folders for the workspace and command line.
use super::{Account, cache::account_lock};
pub(crate) use crate::entities::folder_roles::{Mappings, Role};
use crate::{
    entities::{folder_roles::Store, inbox::Folder},
    shared::data::{data_dir, database_path},
};
use anyhow::{Result, ensure};

pub(crate) fn load(account: &Account) -> Result<Mappings> {
    Store::open(&data_dir()?)?.load(&account.incoming_key()?)
}

pub(crate) fn set(account: &Account, role: Role, folder: Option<&str>) -> Result<Mappings> {
    let key = account.incoming_key()?;
    let _lock = account_lock(&database_path()?, &key)?;
    if let Some(folder) = folder {
        ensure!(
            !folder.eq_ignore_ascii_case("INBOX"),
            "Choose a folder other than INBOX"
        );
        ensure!(
            super::folders(account, false)?
                .iter()
                .any(|f| f.selectable && f.name == folder),
            "Folder is missing or not selectable in the saved catalog. Refresh the account's folder list."
        );
    }
    Store::open(&data_dir()?)?.set(&key, role, folder)
}

pub(crate) fn resolve(mapped: &Mappings, folders: &[Folder], role: Role) -> Option<String> {
    let mut candidates = folders
        .iter()
        .filter(|f| f.selectable && !f.name.eq_ignore_ascii_case("INBOX"));
    if let Some(folder) = mapped.get(&role) {
        return candidates
            .find(|f| &f.name == folder)
            .map(|f| f.name.clone());
    }
    let mut candidates = candidates.filter(|f| {
        f.flags
            .iter()
            .any(|flag| flag.eq_ignore_ascii_case(role.flag()))
    });
    let first = candidates.next()?;
    candidates.next().is_none().then(|| first.name.clone())
}

#[cfg(test)]
mod tests;
