//! Account-owned, editable text templates. Drafts only store expanded text.
use std::{path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snippet {
    pub id: Uuid,
    pub revision: i64,
    pub title: String,
    pub body: String,
}

impl Snippet {
    pub fn new(body: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            revision: 0,
            title: String::new(),
            body,
        }
    }
}

pub(crate) struct Library {
    db: Connection,
    owner: String,
}

impl Library {
    pub fn open(dir: &Path, owner: String) -> Result<Self> {
        let db = Connection::open(dir.join("snippets.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS snippets(
            owner TEXT NOT NULL, id TEXT NOT NULL, revision INTEGER NOT NULL,
            title TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(owner,id)
        )",
        )?;
        Ok(Self { db, owner })
    }

    pub fn list(&self) -> Result<Vec<Snippet>> {
        let mut query = self.db.prepare(
            "SELECT id,revision,title,body FROM snippets WHERE owner=? ORDER BY title COLLATE NOCASE,id"
        )?;
        let mut rows = query.query([&self.owner])?;
        let mut list = Vec::new();
        while let Some(row) = rows.next()? {
            list.push(Snippet {
                id: Uuid::parse_str(&row.get::<_, String>(0)?).context("Invalid template ID")?,
                revision: row.get(1)?,
                title: row.get(2)?,
                body: row.get(3)?,
            });
        }
        Ok(list)
    }

    pub fn save(&self, item: &Snippet) -> Result<()> {
        let title = item.title.trim();
        ensure!(
            !title.is_empty() && !title.chars().any(char::is_control),
            "Enter a template name on one line"
        );
        ensure!(!item.body.trim().is_empty(), "Enter template text");
        let id = item.id.to_string();
        let changed = if item.revision == 0 {
            self.db.execute(
                "INSERT INTO snippets(owner,id,revision,title,body) VALUES(?,?,1,?,?)",
                params![self.owner, id, title, item.body],
            )?
        } else {
            self.db.execute(
                "UPDATE snippets SET title=?1, body=?2, revision=revision+1
                WHERE owner=?3 AND id=?4 AND revision=?5",
                params![title, item.body, self.owner, id, item.revision],
            )?
        };
        ensure!(
            changed == 1,
            "Template changed in another window. Reopen the library to review it."
        );
        Ok(())
    }

    pub fn delete(&self, item: &Snippet) -> Result<()> {
        let changed = self.db.execute(
            "DELETE FROM snippets WHERE owner=? AND id=? AND revision=?",
            params![self.owner, item.id.to_string(), item.revision],
        )?;
        ensure!(
            changed == 1,
            "Template changed in another window. Reopen the library to review it."
        );
        Ok(())
    }
}
