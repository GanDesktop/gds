//! Local writing preferences and language-specific personal vocabulary.
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use std::{path::Path, time::Duration};

#[derive(Clone, Debug)]
pub(crate) struct Settings {
    pub language: String,
    pub skip_quotes: bool,
    pub skip_code: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: String::new(),
            skip_quotes: true,
            skip_code: true,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Word {
    pub text: String,
    pub ignored: bool,
}

pub(crate) struct Dictionary(Connection);
impl Dictionary {
    pub fn open(dir: &Path) -> Result<Self> {
        let db = Connection::open(dir.join("spelling.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS spelling_settings(
            id INTEGER PRIMARY KEY CHECK(id=1), language TEXT NOT NULL, skip_quotes INTEGER NOT NULL, skip_code INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS spelling_words(language TEXT NOT NULL, folded TEXT NOT NULL,
            display TEXT NOT NULL, ignored INTEGER NOT NULL, PRIMARY KEY(language,folded))")?;
        Ok(Self(db))
    }
    pub fn settings(&self) -> Result<Settings> {
        Ok(self
            .0
            .query_row(
                "SELECT language,skip_quotes,skip_code FROM spelling_settings WHERE id=1",
                [],
                |r| {
                    Ok(Settings {
                        language: r.get(0)?,
                        skip_quotes: r.get(1)?,
                        skip_code: r.get(2)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }
    pub fn configure(&self, s: &Settings) -> Result<()> {
        self.0.execute("INSERT INTO spelling_settings VALUES(1,?1,?2,?3) ON CONFLICT(id) DO UPDATE SET
            language=excluded.language,skip_quotes=excluded.skip_quotes,skip_code=excluded.skip_code",params![s.language,s.skip_quotes,s.skip_code])?;
        Ok(())
    }
    pub fn words(&self, language: &str) -> Result<Vec<Word>> {
        let mut sql = self.0.prepare(
            "SELECT display,ignored FROM spelling_words WHERE language=? ORDER BY folded",
        )?;
        Ok(sql
            .query_map([language], |r| {
                Ok(Word {
                    text: r.get(0)?,
                    ignored: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn remember(&self, language: &str, w: &Word) -> Result<()> {
        self.0.execute("INSERT INTO spelling_words VALUES(?1,?2,?3,?4)
            ON CONFLICT(language,folded) DO UPDATE SET display=excluded.display,ignored=excluded.ignored",
            params![language,w.text.to_lowercase(),w.text,w.ignored])?;
        Ok(())
    }
    pub fn forget(&self, language: &str, word: &str) -> Result<()> {
        self.0.execute(
            "DELETE FROM spelling_words WHERE language=? AND folded=?",
            params![language, word.to_lowercase()],
        )?;
        Ok(())
    }
}
