use super::*;
use rusqlite::OpenFlags;

impl Archive {
    pub(crate) fn inspect(path: &Path) -> Result<Option<Self>> {
        if !path.try_exists()? {
            return Ok(None);
        }
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_secs(10))?;
        ensure!(
            db.pragma_query_value(None, "application_id", |r| r.get::<_, i32>(0))? == APPLICATION
                && db.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))? == 1,
            "Unsupported local mail database"
        );
        Ok(Some(Self(db)))
    }

    pub(crate) fn contains_hash(&self, folder: &str, hash: &str) -> Result<bool> {
        Ok(self
            .0
            .prepare_cached("SELECT 1 FROM letters WHERE folder=? AND hash=? LIMIT 1")?
            .exists(params![folder, hash])?)
    }

    /// Pin the previewed UUID and name. A concurrent creator cannot silently redirect the import.
    pub(crate) fn migration_folder(&self, id: &str, name: &str, was_present: bool) -> Result<()> {
        if !was_present {
            self.0.execute(
                "INSERT OR IGNORE INTO folders(id,name) VALUES(?,?)",
                params![id, name],
            )?;
        }
        ensure!(
            self.0
                .prepare_cached("SELECT 1 FROM folders WHERE id=? AND name=?")?
                .exists(params![id, name])?,
            "Destination folder changed since preview; preview again"
        );
        Ok(())
    }
}
