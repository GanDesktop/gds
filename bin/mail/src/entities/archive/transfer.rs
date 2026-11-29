//! Per-source cursors refer to the next complete record, never an uncommitted message.
use super::*;
use std::os::unix::ffi::OsStrExt;
impl Archive {
    pub(crate) fn resume(
        &self,
        folder: &str,
        path: &Path,
        fingerprint: &str,
    ) -> Result<(u64, u64)> {
        let (offset, ordinal) = self
            .0
            .query_row(
                "SELECT offset,ordinal FROM imports WHERE folder=? AND path=? AND fingerprint=?",
                params![folder, path.as_os_str().as_bytes(), fingerprint],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?
            .unwrap_or_default();
        Ok((offset.try_into()?, ordinal.try_into()?))
    }
    pub(crate) fn checkpoint(
        &self,
        folder: &str,
        path: &Path,
        fingerprint: &str,
        offset: u64,
        ordinal: u64,
    ) -> Result<()> {
        self.0.execute("INSERT INTO imports VALUES(?,?,?,?,?) ON CONFLICT(folder,path) DO UPDATE SET fingerprint=excluded.fingerprint,offset=excluded.offset,ordinal=excluded.ordinal WHERE imports.fingerprint<>excluded.fingerprint OR imports.offset<=excluded.offset",params![folder,path.as_os_str().as_bytes(),fingerprint,i64::try_from(offset)?,i64::try_from(ordinal)?])?;
        Ok(())
    }
    pub(crate) fn finish(&self, folder: &str, path: &Path, fingerprint: &str) -> Result<()> {
        self.0.execute(
            "DELETE FROM imports WHERE folder=? AND path=? AND fingerprint=?",
            params![folder, path.as_os_str().as_bytes(), fingerprint],
        )?;
        Ok(())
    }
    pub(crate) fn transfer_directory(&self) -> Result<std::path::PathBuf> {
        let db = Path::new(self.0.path().context("Missing archive database path")?);
        Ok(db
            .parent()
            .context("Missing archive directory")?
            .join("local-mail-transfers"))
    }
    /// Capture the export membership before streaming so incoming mail cannot shift a page.
    pub(crate) fn members(&self, folder: &str) -> Result<Vec<(String, String, String)>> {
        self.require_folder(folder)?;
        Ok(self.0.prepare("SELECT l.id,l.hash,o.date FROM letters l JOIN objects o ON o.hash=l.hash WHERE l.folder=? ORDER BY l.rowid")?.query_map([folder],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?.collect::<rusqlite::Result<_>>()?)
    }
}
