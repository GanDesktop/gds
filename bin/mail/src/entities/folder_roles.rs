//! Per-account user overrides for the server's SPECIAL-USE attributes.
use anyhow::Result;
use rusqlite::{Connection, params};
use std::{collections::BTreeMap, path::Path, time::Duration};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Role {
    Drafts,
    Sent,
    Archive,
    Junk,
    Trash,
}

impl Role {
    pub const ALL: [Self; 5] = [
        Self::Archive,
        Self::Junk,
        Self::Trash,
        Self::Drafts,
        Self::Sent,
    ];
    pub const fn flag(self) -> &'static str {
        match self {
            Self::Drafts => r"\Drafts",
            Self::Sent => r"\Sent",
            Self::Archive => r"\Archive",
            Self::Junk => r"\Junk",
            Self::Trash => r"\Trash",
        }
    }
}

pub(crate) type Mappings = BTreeMap<Role, String>;
pub(crate) struct Store(Connection);
impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        let db = Connection::open(dir.join("folder-roles.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS roles (account TEXT NOT NULL,role TEXT NOT NULL,folder TEXT NOT NULL,PRIMARY KEY(account,role));")?;
        Ok(Self(db))
    }
    pub fn load(&self, account: &str) -> Result<Mappings> {
        let mut stmt = self
            .0
            .prepare("SELECT role,folder FROM roles WHERE account=?")?;
        let mut rows = stmt.query([account])?;
        let mut mapped = Mappings::new();
        while let Some(row) = rows.next()? {
            let flag: String = row.get(0)?;
            if let Some(role) = Role::ALL.into_iter().find(|r| r.flag() == flag) {
                mapped.insert(role, row.get(1)?);
            }
        }
        Ok(mapped)
    }
    pub fn set(&self, account: &str, role: Role, folder: Option<&str>) -> Result<Mappings> {
        if let Some(folder) = folder {
            self.0.execute("INSERT INTO roles VALUES(?,?,?) ON CONFLICT(account,role) DO UPDATE SET folder=excluded.folder",params![account,role.flag(),folder])?;
        } else {
            self.0.execute(
                "DELETE FROM roles WHERE account=? AND role=?",
                params![account, role.flag()],
            )?;
        }
        self.load(account)
    }
    pub fn renamed(
        &self,
        account: &str,
        old: &str,
        new: &str,
        delimiter: Option<&str>,
    ) -> Result<Mappings> {
        self.0.execute("UPDATE roles SET folder=CASE WHEN folder=?2 THEN ?3 ELSE ?3||substr(folder,length(?2)+1) END WHERE account=?1 AND (folder=?2 OR (?4 IS NOT NULL AND substr(folder,1,length(?2||?4))=?2||?4))",params![account,old,new,delimiter])?;
        self.load(account)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overrides_are_per_account_and_follow_exact_folder_hierarchy() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path()).unwrap();
        store.set("one", Role::Archive, Some("项目/归档")).unwrap();
        store.set("one", Role::Trash, Some("项目组/回收")).unwrap();
        store.set("two", Role::Archive, Some("项目/归档")).unwrap();
        let mapped = store.renamed("one", "项目", "工作", Some("/")).unwrap();
        assert_eq!(mapped[&Role::Archive], "工作/归档");
        assert_eq!(mapped[&Role::Trash], "项目组/回收");
        assert_eq!(store.load("two").unwrap()[&Role::Archive], "项目/归档");
        assert!(
            !store
                .set("one", Role::Archive, None)
                .unwrap()
                .contains_key(&Role::Archive)
        );
    }
}
