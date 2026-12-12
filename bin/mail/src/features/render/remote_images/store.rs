//! Two-tier (L1 in-memory LRU + L2 persistent SQLite) HTTP cache for remote mail images.
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
};

use blitz_traits::net::Bytes;
use rusqlite::{Connection, OptionalExtension, params};

use super::policy::CacheMeta;
use crate::{entities::message::raster, shared::data::open_private_database};

const L1_MAX_ENTRIES: usize = 128;
const L1_MAX_BYTES: usize = 32 * 1024 * 1024;
const L2_MAX_ENTRIES: usize = 2_000;
const L2_MAX_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct CachedImage {
    pub bytes: Bytes,
    pub meta: CacheMeta,
}

#[derive(Clone)]
pub(super) enum Lookup {
    Fresh(Bytes),
    Stale(CachedImage),
    Miss,
}

struct MemoryLru {
    order: VecDeque<String>,
    entries: HashMap<String, CachedImage>,
    total_bytes: usize,
    max_entries: usize,
    max_bytes: usize,
}

impl MemoryLru {
    fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            order: VecDeque::new(),
            entries: HashMap::new(),
            total_bytes: 0,
            max_entries,
            max_bytes,
        }
    }

    fn get(&mut self, url: &str) -> Option<CachedImage> {
        let entry = self.entries.get(url)?.clone();
        if let Some(pos) = self.order.iter().position(|k| k == url) {
            self.order.remove(pos);
            self.order.push_back(url.to_owned());
        }
        Some(entry)
    }

    fn remove(&mut self, url: &str) {
        if let Some(old) = self.entries.remove(url) {
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes.len());
            if let Some(pos) = self.order.iter().position(|k| k == url) {
                self.order.remove(pos);
            }
        }
    }

    fn insert(&mut self, url: String, entry: CachedImage) {
        let len = entry.bytes.len();
        if len > raster::MAX_RASTER_BYTES || len > self.max_bytes {
            return;
        }
        self.remove(&url);
        while (self.entries.len() >= self.max_entries || self.total_bytes + len > self.max_bytes)
            && let Some(evict) = self.order.pop_front()
        {
            if let Some(removed) = self.entries.remove(&evict) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes.len());
            }
        }
        self.total_bytes += len;
        self.order.push_back(url.clone());
        self.entries.insert(url, entry);
    }
}

pub(super) struct ImageCacheStore {
    memory: MemoryLru,
    disk: Option<Connection>,
    disk_max_entries: usize,
    disk_max_bytes: usize,
}

impl ImageCacheStore {
    pub(super) fn open_default() -> Self {
        #[cfg(test)]
        let disk = Connection::open_in_memory().and_then(init_schema).ok();
        #[cfg(not(test))]
        let disk = crate::shared::data::cache_dir()
            .ok()
            .map(|dir| dir.join("remote-images.sqlite3"))
            .and_then(|path| open_disk(&path).ok());
        Self {
            memory: MemoryLru::new(L1_MAX_ENTRIES, L1_MAX_BYTES),
            disk,
            disk_max_entries: L2_MAX_ENTRIES,
            disk_max_bytes: L2_MAX_BYTES,
        }
    }

    #[cfg(test)]
    pub(super) fn open_at(
        path: &Path,
        l1_entries: usize,
        l1_bytes: usize,
        l2_entries: usize,
        l2_bytes: usize,
    ) -> Self {
        Self {
            memory: MemoryLru::new(l1_entries, l1_bytes),
            disk: open_disk(path).ok(),
            disk_max_entries: l2_entries,
            disk_max_bytes: l2_bytes,
        }
    }

    pub(super) fn lookup(&mut self, url: &str, now: i64) -> Lookup {
        if let Some(entry) = self.memory.get(url) {
            if let Some(db) = self.disk.as_ref() {
                let _ = db.execute(
                    "UPDATE remote_images SET last_used_at = ?1 WHERE url = ?2 AND last_used_at < ?1",
                    params![now, url],
                );
            }
            return classify(entry, now);
        }
        let Some(entry) = self.load_from_disk(url, now) else {
            return Lookup::Miss;
        };
        self.memory.insert(url.to_owned(), entry.clone());
        classify(entry, now)
    }

    pub(super) fn store(&mut self, url: String, bytes: Bytes, meta: CacheMeta, now: i64) {
        if bytes.len() > raster::MAX_RASTER_BYTES {
            return;
        }
        let entry = CachedImage {
            bytes: bytes.clone(),
            meta: meta.clone(),
        };
        self.memory.insert(url.clone(), entry);
        self.write_to_disk(&url, &bytes, &meta, now);
    }

    /// Update freshness/validators in L1 and L2 after a `304 Not Modified` without rewriting the blob.
    pub(super) fn refresh_meta(&mut self, url: &str, bytes: Bytes, meta: CacheMeta, now: i64) {
        self.memory.insert(
            url.to_owned(),
            CachedImage {
                bytes,
                meta: meta.clone(),
            },
        );
        if let Some(db) = self.disk.as_ref() {
            let _ = db.execute(
                "UPDATE remote_images
                 SET stored_at = ?1, fresh_until = ?2, must_revalidate = ?3,
                     no_cache = ?4, etag = ?5, last_modified = ?6, last_used_at = ?7
                 WHERE url = ?8",
                params![
                    meta.stored_at,
                    meta.fresh_until,
                    i64::from(meta.must_revalidate),
                    i64::from(meta.no_cache),
                    meta.etag.as_deref(),
                    meta.last_modified.as_deref(),
                    now,
                    url,
                ],
            );
        }
    }

    pub(super) fn evict(&mut self, url: &str) {
        self.memory.remove(url);
        if let Some(db) = self.disk.as_ref() {
            let _ = db.execute("DELETE FROM remote_images WHERE url = ?1", [url]);
        }
    }

    fn load_from_disk(&self, url: &str, now: i64) -> Option<CachedImage> {
        let db = self.disk.as_ref()?;
        let row: Option<(
            Vec<u8>,
            i64,
            i64,
            i64,
            i64,
            Option<String>,
            Option<String>,
        )> = db
            .query_row(
                "SELECT body, stored_at, fresh_until, must_revalidate, no_cache, etag, last_modified
                 FROM remote_images WHERE url = ?1",
                [url],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()
            .ok()?;
        let (body, stored_at, fresh_until, must_revalidate, no_cache, etag, last_modified) = row?;
        // Re-validate cached raster integrity on disk reload in case the cache file was corrupted.
        if raster::inspect(&body).is_none() {
            let _ = db.execute("DELETE FROM remote_images WHERE url = ?1", [url]);
            return None;
        }
        let _ = db.execute(
            "UPDATE remote_images SET last_used_at = ?1 WHERE url = ?2",
            params![now, url],
        );
        Some(CachedImage {
            bytes: Bytes::from(body),
            meta: CacheMeta {
                stored_at,
                fresh_until,
                must_revalidate: must_revalidate != 0,
                no_cache: no_cache != 0,
                etag,
                last_modified,
            },
        })
    }

    fn write_to_disk(&self, url: &str, bytes: &[u8], meta: &CacheMeta, now: i64) {
        let Some(db) = self.disk.as_ref() else {
            return;
        };
        if bytes.len() > self.disk_max_bytes {
            return;
        }
        let Ok(size) = i64::try_from(bytes.len()) else {
            return;
        };
        if db
            .execute(
                "INSERT INTO remote_images(
                    url, body, size, stored_at, fresh_until, must_revalidate,
                    no_cache, etag, last_modified, last_used_at
                 ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(url) DO UPDATE SET
                    body = excluded.body,
                    size = excluded.size,
                    stored_at = excluded.stored_at,
                    fresh_until = excluded.fresh_until,
                    must_revalidate = excluded.must_revalidate,
                    no_cache = excluded.no_cache,
                    etag = excluded.etag,
                    last_modified = excluded.last_modified,
                    last_used_at = excluded.last_used_at",
                params![
                    url,
                    bytes,
                    size,
                    meta.stored_at,
                    meta.fresh_until,
                    i64::from(meta.must_revalidate),
                    i64::from(meta.no_cache),
                    meta.etag.as_deref(),
                    meta.last_modified.as_deref(),
                    now,
                ],
            )
            .is_err()
        {
            return;
        }
        prune_disk(db, self.disk_max_entries, self.disk_max_bytes);
    }
}

fn classify(entry: CachedImage, now: i64) -> Lookup {
    if entry.meta.is_fresh(now) {
        Lookup::Fresh(entry.bytes)
    } else if entry.meta.has_validator() {
        Lookup::Stale(entry)
    } else {
        Lookup::Miss
    }
}

fn init_schema(db: Connection) -> rusqlite::Result<Connection> {
    db.busy_timeout(std::time::Duration::from_millis(500))?;
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS remote_images (
             url TEXT PRIMARY KEY,
             body BLOB NOT NULL,
             size INTEGER NOT NULL,
             stored_at INTEGER NOT NULL,
             fresh_until INTEGER NOT NULL,
             must_revalidate INTEGER NOT NULL DEFAULT 0,
             no_cache INTEGER NOT NULL DEFAULT 0,
             etag TEXT,
             last_modified TEXT,
             last_used_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_remote_images_lru ON remote_images(last_used_at);",
    )?;
    Ok(db)
}

fn open_disk(path: &Path) -> rusqlite::Result<Connection> {
    let db = open_private_database(path)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.into()))?;
    init_schema(db)
}

fn prune_disk(db: &Connection, max_entries: usize, max_bytes: usize) {
    let Ok((mut count, mut total)): rusqlite::Result<(i64, i64)> = db.query_row(
        "SELECT COUNT(*), COALESCE(SUM(size), 0) FROM remote_images",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ) else {
        return;
    };
    let max_entries = max_entries as i64;
    let max_bytes = max_bytes as i64;
    if count <= max_entries && total <= max_bytes {
        return;
    }
    let Ok(mut stmt) =
        db.prepare("SELECT url, size FROM remote_images ORDER BY last_used_at ASC, rowid ASC")
    else {
        return;
    };
    let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) else {
        return;
    };
    let mut victim_urls = Vec::new();
    for row in rows.flatten() {
        if count <= max_entries && total <= max_bytes {
            break;
        }
        victim_urls.push(row.0);
        count -= 1;
        total = (total - row.1).max(0);
    }
    drop(stmt);
    for url in victim_urls {
        let _ = db.execute("DELETE FROM remote_images WHERE url = ?1", [url]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_png(color: [u8; 4]) -> Bytes {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(8, 8, image::Rgba(color))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        Bytes::from(out)
    }

    #[test]
    fn persists_across_restarts_and_evicts_lru_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("remote-images.sqlite3");
        let img_a = sample_png([200, 10, 10, 255]);
        let img_b = sample_png([10, 200, 10, 255]);
        let img_c = sample_png([10, 10, 200, 255]);

        {
            let mut store = ImageCacheStore::open_at(&db_path, 4, 1024 * 1024, 2, 1024 * 1024);
            store.store(
                "https://cdn.example/a.png".into(),
                img_a.clone(),
                CacheMeta {
                    stored_at: 1000,
                    fresh_until: 5000,
                    must_revalidate: false,
                    no_cache: false,
                    etag: Some("\"a\"".into()),
                    last_modified: None,
                },
                1000,
            );
            store.store(
                "https://cdn.example/b.png".into(),
                img_b.clone(),
                CacheMeta {
                    stored_at: 1001,
                    fresh_until: 5000,
                    must_revalidate: false,
                    no_cache: false,
                    etag: Some("\"b\"".into()),
                    last_modified: None,
                },
                1001,
            );
            // Touch `a` so `b` becomes least recently used.
            assert!(matches!(
                store.lookup("https://cdn.example/a.png", 1010),
                Lookup::Fresh(_)
            ));
            // Insert `c` -> exceeds L2 cap of 2 entries, evicting `b`.
            store.store(
                "https://cdn.example/c.png".into(),
                img_c.clone(),
                CacheMeta {
                    stored_at: 1020,
                    fresh_until: 5000,
                    must_revalidate: false,
                    no_cache: false,
                    etag: None,
                    last_modified: None,
                },
                1020,
            );
        }

        // Simulate app restart with fresh empty L1 memory cache.
        let mut reopened = ImageCacheStore::open_at(&db_path, 4, 1024 * 1024, 2, 1024 * 1024);
        match reopened.lookup("https://cdn.example/a.png", 2000) {
            Lookup::Fresh(bytes) => assert_eq!(bytes, img_a),
            _ => panic!("expected fresh disk hit for a.png"),
        }
        assert!(matches!(
            reopened.lookup("https://cdn.example/b.png", 2000),
            Lookup::Miss
        ));
        match reopened.lookup("https://cdn.example/c.png", 2000) {
            Lookup::Fresh(bytes) => assert_eq!(bytes, img_c),
            _ => panic!("expected fresh disk hit for c.png"),
        }

        // After expiration, `a` (has ETag) becomes Stale for 304 revalidation, while `c` (no validator) is Miss.
        assert!(matches!(
            reopened.lookup("https://cdn.example/a.png", 6000),
            Lookup::Stale(_)
        ));
        assert!(matches!(
            reopened.lookup("https://cdn.example/c.png", 6000),
            Lookup::Miss
        ));

        // 304 metadata refresh restores freshness without rewriting blob.
        reopened.refresh_meta(
            "https://cdn.example/a.png",
            img_a.clone(),
            CacheMeta {
                stored_at: 6000,
                fresh_until: 9000,
                must_revalidate: false,
                no_cache: false,
                etag: Some("\"a\"".into()),
                last_modified: None,
            },
            6000,
        );
        let mut reopened2 = ImageCacheStore::open_at(&db_path, 4, 1024 * 1024, 2, 1024 * 1024);
        assert!(matches!(
            reopened2.lookup("https://cdn.example/a.png", 7000),
            Lookup::Fresh(_)
        ));
    }
}
