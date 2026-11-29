//! A virtual folder stores its query and original account scope, never a second copy of mail.
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};
use uuid::Uuid;

use super::inbox::search::Criteria;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Origin {
    All {
        folder: Option<String>,
    },
    Account {
        profile: String,
        folder: Option<String>,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Definition {
    pub phrase: String,
    pub criteria: Criteria,
    pub origin: Origin,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Saved {
    pub id: Uuid,
    pub revision: i64,
    pub name: String,
    pub query: Definition,
}

pub(crate) struct Library(Connection);
impl Library {
    pub fn open(path: &Path) -> Result<Self> {
        let cx = Connection::open(path)?;
        cx.busy_timeout(Duration::from_secs(5))?;
        cx.execute_batch("CREATE TABLE IF NOT EXISTS searches(
            id TEXT PRIMARY KEY, revision INTEGER NOT NULL, name TEXT NOT NULL, definition TEXT NOT NULL)")?;
        Ok(Self(cx))
    }

    pub fn list(&self) -> Result<Vec<Saved>> {
        let mut statement = self.0.prepare(
            "SELECT id,revision,name,definition FROM searches ORDER BY name COLLATE NOCASE,id",
        )?;
        let mut rows = statement.query([])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            items.push(Saved {
                id: Uuid::parse_str(&row.get::<_, String>(0)?)?,
                revision: row.get(1)?,
                name: row.get(2)?,
                query: serde_json::from_str(&row.get::<_, String>(3)?)?,
            });
        }
        Ok(items)
    }

    pub fn save(&self, prior: Option<&Saved>, name: &str, query: Definition) -> Result<Saved> {
        let name = name.trim();
        ensure!(
            !name.is_empty() && !name.chars().any(char::is_control),
            "Enter a name for the saved search"
        );
        let filters = query.criteria.filters()?;
        ensure!(
            !query.phrase.trim().is_empty() || filters != Default::default(),
            "Enter a phrase or choose at least one filter"
        );
        let id = prior.map_or_else(Uuid::new_v4, |s| s.id);
        let encoded = serde_json::to_string(&query)?;
        let revision = match prior {
            Some(old) => {
                ensure!(self.0.execute("UPDATE searches SET revision=revision+1,name=?1,definition=?2 WHERE id=?3 AND revision=?4",
                    params![name,encoded,id.to_string(),old.revision])?==1,"This search changed in another window. Reopen it before saving");
                old.revision + 1
            }
            None => {
                self.0.execute(
                    "INSERT INTO searches VALUES(?1,1,?2,?3)",
                    params![id.to_string(), name, encoded],
                )?;
                1
            }
        };
        Ok(Saved {
            id,
            revision,
            name: name.into(),
            query,
        })
    }

    pub fn remove(&self, saved: &Saved) -> Result<()> {
        ensure!(
            self.0.execute(
                "DELETE FROM searches WHERE id=?1 AND revision=?2",
                params![saved.id.to_string(), saved.revision]
            )? == 1,
            "This search changed in another window. Reopen it before removing"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
