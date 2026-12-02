//! Desktop MIME clipboard used by the viewer and screenshot workflows.

#[cfg(test)]
mod tests;

use std::{path::PathBuf, sync::Arc};

use gds::service::{
    desktop::file_uri::{
        local_hostname, parse_gnome_copied_files, parse_local_uri_list_with_host,
        parse_strict_local_file_url_with_host,
    },
    image::source::{Format, MIME_TYPES, MemoryOrigin, Origin},
    task_manager::Scope,
};
use zgui::platform::{ClipboardKind, ClipboardMime, ClipboardMimeOffer};
use zgui::prelude::try_use_clipboard;

const URI_LIST: &str = "text/uri-list";
const GNOME_FILES: &str = "x-special/gnome-copied-files";
const MAX_URI_LIST_BYTES: usize = 1024 * 1024;
const MAX_IMAGE_CLIPBOARD_BYTES: usize = 128 * 1024 * 1024;

/// Lightweight descriptor of what the clipboard currently holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardOfferKind {
    LocalImageFile(PathBuf),
    RawImageMime(Format),
}

/// Probes the current clipboard selection without transferring raw image pixel payloads.
pub async fn probe_offer(tasks: Scope) -> Option<ClipboardOfferKind> {
    let clip = try_use_clipboard()?;
    let offer = clip
        .read_mime(
            ClipboardKind::Standard,
            probe_mime_types(),
            MAX_URI_LIST_BYTES,
        )
        .await
        .ok()??;
    offer_from_mime_offer(offer, &tasks).await
}

/// Reads an image [`Origin`] from the system clipboard, preferring existing local image URIs.
///
/// # Errors
/// Returns an error if the clipboard service is unavailable or MIME reading fails.
pub async fn read_origin(tasks: Scope) -> anyhow::Result<Option<Origin>> {
    let clip = try_use_clipboard().ok_or_else(|| anyhow::anyhow!("Clipboard unavailable"))?;
    let Some(offer) = clip
        .read_mime(
            ClipboardKind::Standard,
            requested_mime_types(),
            MAX_IMAGE_CLIPBOARD_BYTES,
        )
        .await?
    else {
        return Ok(None);
    };
    Ok(origin_from_mime_offer(offer, &tasks).await)
}

/// Publishes PNG-encoded image bytes to the system clipboard.
///
/// # Errors
/// Returns an error if the clipboard service is unavailable or refuses the write.
pub async fn write_png(bytes: Vec<u8>) -> anyhow::Result<()> {
    let clip = try_use_clipboard().ok_or_else(|| anyhow::anyhow!("Clipboard unavailable"))?;
    clip.write_mime(
        ClipboardKind::Standard,
        vec![ClipboardMime::new(Format::Png.mime_type(), bytes)],
        None,
    )
    .await?;
    Ok(())
}

/// Writes plain UTF-8 text to the system clipboard.
pub fn write_text(text: String) -> bool {
    let Some(clip) = try_use_clipboard() else {
        return false;
    };
    clip.set_text(ClipboardKind::Standard, text);
    true
}

fn probe_mime_types() -> Vec<String> {
    vec![GNOME_FILES.to_owned(), URI_LIST.to_owned()]
}

fn requested_mime_types() -> Vec<String> {
    let mut types = Vec::with_capacity(2 + MIME_TYPES.len());
    types.push(GNOME_FILES.to_owned());
    types.push(URI_LIST.to_owned());
    types.extend(MIME_TYPES.iter().map(|mime| (*mime).to_owned()));
    types
}

async fn first_existing_file(candidates: Vec<PathBuf>, tasks: &Scope) -> Option<PathBuf> {
    if candidates.is_empty() {
        return None;
    }
    tasks
        .spawn_blocking_named("clipboard-verify-local-files", move || {
            candidates
                .into_iter()
                .find(|path| path.is_file() && Format::from_path(path).is_some())
        })
        .await
        .ok()
        .flatten()
}

async fn offer_from_mime_offer(
    offer: ClipboardMimeOffer,
    tasks: &Scope,
) -> Option<ClipboardOfferKind> {
    let candidates = extract_candidate_local_image_paths(&offer);
    let raw_format = first_raw_mime_format(&offer);
    drop(offer);
    if let Some(path) = first_existing_file(candidates, tasks).await {
        return Some(ClipboardOfferKind::LocalImageFile(path));
    }
    raw_format.map(ClipboardOfferKind::RawImageMime)
}

async fn origin_from_mime_offer(offer: ClipboardMimeOffer, tasks: &Scope) -> Option<Origin> {
    let candidates = extract_candidate_local_image_paths(&offer);
    if let Some(path) = first_existing_file(candidates, tasks).await {
        return Some(Origin::local(path));
    }
    let (format, bytes) = select_raw_mime_entry(&offer)?;
    Some(Origin::Memory {
        kind: MemoryOrigin::Clipboard,
        bytes: Arc::from(bytes),
        format_hint: Some(format),
    })
}

fn select_raw_mime_entry(offer: &ClipboardMimeOffer) -> Option<(Format, &[u8])> {
    for mime in MIME_TYPES {
        if let Some(entry) = offer.entries.iter().find(|entry| entry.mime_type == *mime)
            && !entry.bytes.is_empty()
            && let Some(format) = Format::from_mime(&entry.mime_type)
        {
            return Some((format, entry.bytes.as_slice()));
        }
    }
    None
}

fn first_raw_mime_format(offer: &ClipboardMimeOffer) -> Option<Format> {
    MIME_TYPES
        .iter()
        .find(|mime| offer.offers_mime(mime))
        .and_then(|mime| Format::from_mime(mime))
}

fn extract_candidate_local_image_paths(offer: &ClipboardMimeOffer) -> Vec<PathBuf> {
    extract_candidate_local_image_paths_with_host(offer, local_hostname().as_deref())
}

fn extract_candidate_local_image_paths_with_host(
    offer: &ClipboardMimeOffer,
    hostname: Option<&str>,
) -> Vec<PathBuf> {
    if let Some(gnome) = offer
        .entries
        .iter()
        .find(|entry| entry.mime_type == GNOME_FILES)
        && gnome.bytes.len() <= MAX_URI_LIST_BYTES
        && let Ok(text) = std::str::from_utf8(&gnome.bytes)
        && let Some((_, uris)) = parse_gnome_copied_files(text)
    {
        return uris
            .into_iter()
            .filter_map(|uri| parse_strict_local_file_url_with_host(uri, hostname))
            .filter(|path| Format::from_path(path).is_some())
            .collect();
    }

    if let Some(uri_list) = offer
        .entries
        .iter()
        .find(|entry| entry.mime_type == URI_LIST)
        && uri_list.bytes.len() <= MAX_URI_LIST_BYTES
        && let Ok(text) = std::str::from_utf8(&uri_list.bytes)
    {
        return parse_local_uri_list_with_host(text, hostname)
            .into_iter()
            .filter(|path| Format::from_path(path).is_some())
            .collect();
    }

    Vec::new()
}
