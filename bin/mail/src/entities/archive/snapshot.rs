//! A single SQLite snapshot includes every folder, provenance record and original MIME object.
use super::*;
use std::fs::File;
impl Archive {
    pub(crate) fn backup(&self, destination: &Path) -> Result<()> {
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let tmp = tempfile::NamedTempFile::new_in(parent)?;
        self.0.execute(
            "VACUUM INTO ?",
            [tmp.path().to_str().context("Invalid backup path")?],
        )?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(destination)
            .context("Choose a new backup filename")?;
        File::open(parent)?.sync_all()?;
        Ok(())
    }

    pub(crate) fn restore(&mut self, source: &Path) -> Result<usize> {
        let canonical = source.canonicalize()?;
        ensure!(canonical.is_file(), "Choose a local mail backup");
        let mut uri = url::Url::from_file_path(canonical)
            .map_err(|_| anyhow::anyhow!("Invalid backup path"))?;
        uri.query_pairs_mut().append_pair("mode", "ro");
        self.0
            .execute("ATTACH DATABASE ? AS snapshot", [uri.as_str()])?;
        let result = self.merge_snapshot();
        self.0.execute("DETACH DATABASE snapshot", [])?;
        result
    }

    fn merge_snapshot(&mut self) -> Result<usize> {
        let tx = self.0.transaction()?;
        ensure!(
            tx.query_row("PRAGMA snapshot.application_id", [], |r| r.get::<_, i32>(0))?
                == APPLICATION
                && tx.query_row("PRAGMA snapshot.user_version", [], |r| r.get::<_, i32>(0))? == 1,
            "Unsupported local mail backup"
        );
        ensure!(
            tx.query_row("PRAGMA snapshot.integrity_check", [], |r| r
                .get::<_, String>(0))?
                == "ok"
                && !tx
                    .prepare("PRAGMA snapshot.foreign_key_check")?
                    .exists([])?,
            "Damaged local mail backup"
        );
        {
            let mut records = tx.prepare(
                "SELECT id FROM snapshot.folders UNION ALL SELECT id FROM snapshot.letters",
            )?;
            for id in records.query_map([], |r| r.get::<_, String>(0))? {
                let id = id?;
                ensure!(
                    Uuid::parse_str(&id).is_ok_and(|uuid| uuid.to_string() == id),
                    "Invalid folder or letter identifier in backup"
                );
            }
        }
        {
            let mut stmt = tx.prepare("SELECT rowid,hash FROM snapshot.objects")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let blob = tx.blob_open(c"snapshot", "objects", "raw", r.get(0)?, true)?;
                ensure!(
                    stream(blob, std::io::sink(), &|| true)?.1 == r.get::<_, String>(1)?,
                    "Backup contains a damaged EML object"
                );
            }
        }
        ensure!(!tx.prepare("SELECT 1 FROM snapshot.folders s JOIN main.folders f ON s.id=f.id OR s.name=f.name WHERE s.id<>f.id OR s.name<>f.name LIMIT 1")?.exists([])?,"Existing folder conflicts with the backup");
        ensure!(!tx.prepare("SELECT 1 FROM snapshot.letters s JOIN main.letters l ON s.id=l.id OR (s.folder=l.folder AND s.remote=l.remote) WHERE s.hash<>l.hash OR s.folder<>l.folder OR s.id<>l.id OR s.remote IS NOT l.remote LIMIT 1")?.exists([])?,"Existing local message conflicts with the backup");
        tx.execute("INSERT INTO main.folders SELECT * FROM snapshot.folders WHERE true ON CONFLICT(id) DO NOTHING",[])?;
        tx.execute("INSERT INTO main.objects SELECT hash,raw,size,sender,subject,date FROM snapshot.objects WHERE true ON CONFLICT(hash) DO NOTHING",[])?;
        let count=tx.execute("INSERT INTO main.letters SELECT id,folder,hash,source,remote FROM snapshot.letters WHERE true ON CONFLICT(id) DO NOTHING",[])?;
        tx.commit()?;
        Ok(count)
    }
}
