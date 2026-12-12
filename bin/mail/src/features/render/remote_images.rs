//! Bounded, proxy-aware remote image fetcher with RFC 9111 two-tier HTTP cache and validation.
mod policy;
mod store;

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use blitz_traits::net::{Bytes, NetHandler};
use serde::Deserialize;
use serde_json::json;

use crate::{entities::message::raster, shared::network::Route};
use policy::{ResponseHeaders, StoreDecision, evaluate_200, merge_304, now_unix};
use store::{CachedImage, ImageCacheStore, Lookup};

const DOCUMENT_MAX_PIXELS: u64 = 48 * 1024 * 1024;

static IMAGE_CACHE: LazyLock<Mutex<ImageCacheStore>> =
    LazyLock::new(|| Mutex::new(ImageCacheStore::open_default()));

/// Return cached image bytes immediately only when the stored entry is still fresh per RFC 9111.
pub(super) fn cached_fresh(url: &str) -> Option<Bytes> {
    let mut cache = IMAGE_CACHE.lock().ok()?;
    match cache.lookup(url, now_unix()) {
        Lookup::Fresh(bytes) => Some(bytes),
        Lookup::Stale(_) | Lookup::Miss => None,
    }
}

#[derive(Deserialize)]
struct FetchedLine {
    id: usize,
    status: u16,
    #[serde(default)]
    b64: Option<String>,
    #[serde(default)]
    headers: ResponseHeaders,
    #[serde(default)]
    request_time: Option<i64>,
    #[serde(default)]
    response_time: Option<i64>,
}

pub(super) type PendingHandlers = HashMap<usize, Vec<(String, Box<dyn NetHandler>)>>;

fn deliver_waiters(pending: &Mutex<PendingHandlers>, id: usize, bytes: &Bytes) {
    let waiters = pending
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&id))
        .unwrap_or_default();
    for (resolved_url, handler) in waiters {
        handler.bytes(resolved_url, bytes.clone());
    }
}

/// Fetch or conditionally revalidate all pending remote image indices concurrently via one
/// isolated network worker, honoring RFC 9111 cache directives and validating raster headers.
pub(super) fn fetch_batch(
    urls: Arc<[String]>,
    pending: Arc<Mutex<PendingHandlers>>,
    route: Route,
    cancelled: Arc<AtomicBool>,
) {
    let candidate_ids: Vec<(usize, &str)> = {
        let Ok(guard) = pending.lock() else {
            return;
        };
        guard
            .keys()
            .filter_map(|&idx| urls.get(idx).map(|u| (idx, u.as_str())))
            .collect()
    };
    if candidate_ids.is_empty() || cancelled.load(Ordering::Relaxed) {
        return;
    }

    let now = now_unix();
    let mut remaining_pixels = DOCUMENT_MAX_PIXELS;
    let mut stale_entries: HashMap<usize, CachedImage> = HashMap::new();
    let mut request_items = Vec::new();

    for (idx, url) in candidate_ids {
        let lookup = IMAGE_CACHE
            .lock()
            .ok()
            .map_or(Lookup::Miss, |mut c| c.lookup(url, now));
        match lookup {
            Lookup::Fresh(bytes) => {
                if let Some(info) = raster::inspect(&bytes)
                    && let Some(next) = remaining_pixels.checked_sub(info.pixels)
                {
                    remaining_pixels = next;
                    deliver_waiters(&pending, idx, &bytes);
                }
            }
            Lookup::Stale(cached) => {
                request_items.push(json!({
                    "id": idx,
                    "url": url,
                    "etag": cached.meta.etag,
                    "last_modified": cached.meta.last_modified,
                }));
                stale_entries.insert(idx, cached);
            }
            Lookup::Miss => {
                request_items.push(json!({
                    "id": idx,
                    "url": url,
                }));
            }
        }
    }

    if request_items.is_empty() || cancelled.load(Ordering::Relaxed) {
        return;
    }

    let executable = std::env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into());
    let mut command = Command::new(executable);
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    if route.configure(&mut command).is_err() {
        return;
    }
    let Ok(mut child) = command
        .args([
            "-I",
            "-c",
            &crate::shared::network::python(include_str!("remote_images.py")),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };

    let payload = json!({
        "items": request_items,
        "max_bytes": raster::MAX_RASTER_BYTES,
    });
    if let Some(mut stdin) = child.stdin.take()
        && let Ok(encoded) = serde_json::to_vec(&payload)
    {
        let _ = stdin.write_all(&encoded);
    }

    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return;
    };
    let reader = BufReader::new(stdout);
    for line in reader.lines() {
        if cancelled.load(Ordering::Relaxed) {
            let _ = child.kill();
            break;
        }
        let Ok(line) = line else {
            break;
        };
        let Ok(item) = serde_json::from_str::<FetchedLine>(&line) else {
            continue;
        };
        let fallback_now = now_unix();
        let req_time = item.request_time.unwrap_or(fallback_now);
        let resp_time = item.response_time.unwrap_or(fallback_now);

        match item.status {
            304 => {
                let Some(stale) = stale_entries.remove(&item.id) else {
                    continue;
                };
                let Some(info) = raster::inspect(&stale.bytes) else {
                    continue;
                };
                let Some(next_pixels) = remaining_pixels.checked_sub(info.pixels) else {
                    continue;
                };
                remaining_pixels = next_pixels;
                if let Some(target_url) = urls.get(item.id)
                    && let Ok(mut cache) = IMAGE_CACHE.lock()
                {
                    match merge_304(&stale.meta, &item.headers, req_time, resp_time) {
                        StoreDecision::Store(meta) => {
                            cache.refresh_meta(target_url, stale.bytes.clone(), meta, resp_time);
                        }
                        StoreDecision::EvictAndSkip | StoreDecision::UseOnce => {
                            cache.evict(target_url);
                        }
                    }
                }
                deliver_waiters(&pending, item.id, &stale.bytes);
            }
            404 | 410 => {
                stale_entries.remove(&item.id);
                if let Some(target_url) = urls.get(item.id)
                    && let Ok(mut cache) = IMAGE_CACHE.lock()
                {
                    cache.evict(target_url);
                }
            }
            200..=299 => {
                stale_entries.remove(&item.id);
                let Some(b64) = item.b64 else {
                    continue;
                };
                let Ok(raw) = STANDARD.decode(b64) else {
                    continue;
                };
                let Some(info) = raster::inspect(&raw) else {
                    continue;
                };
                let Some(next_pixels) = remaining_pixels.checked_sub(info.pixels) else {
                    continue;
                };
                remaining_pixels = next_pixels;
                let bytes = Bytes::from(raw);
                if let Some(target_url) = urls.get(item.id)
                    && let Ok(mut cache) = IMAGE_CACHE.lock()
                {
                    match evaluate_200(&item.headers, req_time, resp_time) {
                        StoreDecision::Store(meta) => {
                            cache.store(target_url.clone(), bytes.clone(), meta, resp_time);
                        }
                        StoreDecision::EvictAndSkip | StoreDecision::UseOnce => {
                            cache.evict(target_url);
                        }
                    }
                }
                deliver_waiters(&pending, item.id, &bytes);
            }
            _ => {}
        }
    }
    let _ = child.wait();

    // RFC 9111 §4.2.4: if revalidation failed due to a transient network error (not 404/410)
    // and the origin did not forbid stale reuse (`must-revalidate` / `no-cache`), serve the
    // cached image rather than leaving broken images when a CDN blips.
    if !cancelled.load(Ordering::Relaxed) {
        for (id, stale) in stale_entries {
            if stale.meta.must_revalidate || stale.meta.no_cache {
                continue;
            }
            if let Some(info) = raster::inspect(&stale.bytes)
                && let Some(next_pixels) = remaining_pixels.checked_sub(info.pixels)
            {
                remaining_pixels = next_pixels;
                deliver_waiters(&pending, id, &stale.bytes);
            }
        }
    }
}
