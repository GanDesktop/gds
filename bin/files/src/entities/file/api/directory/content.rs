//! Content type detection, category derivation, and localized description lookup.
//!
//! Filename rules, aliases, subclasses, generic icon hints, and magic signatures
//! come from Linux `shared-mime-info` (preferring binary `mime.cache` with
//! plain-text fallback). Generated GitHub Linguist tables refine source-code
//! classification and cover modern developer extensions without disk I/O.
//! Unique non-shadowed matches, parent+subclass-only matches (e.g. `.json`,
//! `.opus`), and Linguist C0 code matches complete purely in memory; conflicts
//! delegated to [`disambiguation`] and unmatched filenames use a bounded 8 KiB
//! content probe when enrichment is enabled.

pub(crate) mod descriptions;
mod disambiguation;
mod formats;
mod linguist;
mod service;
pub(crate) use service::{MimeCatalog, MimeGeneration};

use std::{
    ffi::OsStr,
    path::Path,
    sync::{Arc, LazyLock},
};

use super::details::{ContentCategory, ContentType, DetectionSource};
use disambiguation::{ConflictKind, Outcome};
use gds::service::desktop::mime::MimeDatabase;
use linguist::LinguistFallback;

/// Header bytes read for detection. Bounded so browsing never reads whole files.
const HEADER_LEN: u64 = 8 * 1024;

static TEXT_PLAIN_MIME: LazyLock<Arc<str>> = LazyLock::new(|| Arc::from("text/plain"));
static OCTET_STREAM_MIME: LazyLock<Arc<str>> =
    LazyLock::new(|| Arc::from("application/octet-stream"));
static ZEROSIZE_MIME: LazyLock<Arc<str>> = LazyLock::new(|| Arc::from("application/x-zerosize"));

/// Result of zero-I/O filename classification.
pub(super) enum FilenameClassification {
    /// Uniquely resolved without needing disk I/O (Branch A, B0, or C0).
    Resolved(ContentType),
    /// Conflict requiring bounded 8 KiB structural disambiguation (Branch B1);
    /// carries a deterministic fallback for immediate display or when probing is off.
    Ambiguous(ContentType),
    /// No filename rule matched (Branch C); needs content probing when enabled.
    Unmatched,
}

impl FilenameClassification {
    pub(super) fn into_content(self) -> Option<ContentType> {
        match self {
            Self::Resolved(content) | Self::Ambiguous(content) => Some(content),
            Self::Unmatched => None,
        }
    }

    pub(super) fn into_parts(self) -> (Option<ContentType>, bool) {
        match self {
            Self::Resolved(content) => (Some(content), true),
            Self::Ambiguous(fallback) => (Some(fallback), false),
            Self::Unmatched => (None, false),
        }
    }
}

/// Maximum cached MIME-to-ancestor mappings retained in memory (well above `shared-mime-info` size).
const MAX_CACHED_MIME_ANCESTORS: usize = 2048;

impl MimeGeneration {
    /// Full content detection for a single regular file (used by `Entry::inspect`
    /// and Properties). Preloads the localized XML description off the UI thread.
    pub(super) fn detect(&self, name: &OsStr, path: &Path) -> Option<ContentType> {
        let detected = detect_with_database(self.database(), name, path);
        if let Some(mime) = detected.as_ref().and_then(|c| c.mime.as_deref()) {
            self.descriptions().preload_one(mime);
        }
        detected
    }

    /// Base classification for a local regular file: checks an explicit `user.mime_type`
    /// extended attribute before falling back to zero-I/O filename matching.
    ///
    /// Sets `*xattr_supported = false` if the underlying filesystem reports that extended
    /// attributes are unsupported so subsequent entries in the same directory skip the syscall.
    pub(super) fn classify_file_base(
        &self,
        name: &OsStr,
        path: &Path,
        xattr_supported: &mut bool,
    ) -> FilenameClassification {
        if *xattr_supported {
            match gds::service::file_tags::lookup_mime_type(path) {
                gds::service::file_tags::XattrLookup::Present(xattr_mime) => {
                    let canonical = self.database().unalias(&xattr_mime);
                    return FilenameClassification::Resolved(build_from_mime(
                        self.database(),
                        &canonical,
                        Some(name),
                        DetectionSource::Xattr,
                    ));
                }
                gds::service::file_tags::XattrLookup::Unsupported => {
                    *xattr_supported = false;
                }
                gds::service::file_tags::XattrLookup::Absent => {}
            }
        }
        classify_filename_with_database(self.database(), name)
    }

    /// Zero-I/O content classification for callers that never perform content probing
    /// (e.g. remote directories or trash listings).
    pub(crate) fn detect_from_name(&self, name: &OsStr) -> Option<ContentType> {
        classify_filename_with_database(self.database(), name).into_content()
    }

    /// Breadth-first MIME superclasses from `shared-mime-info` for external thumbnailer matching.
    pub(super) fn mime_ancestors(&self, mime: &str) -> Vec<Arc<str>> {
        if let Some(cached) = self
            .ancestors()
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(mime)
        {
            return cached.clone();
        }
        let mut visited = std::collections::HashSet::new();
        let mut queue = std::collections::VecDeque::new();
        let mut ancestors = Vec::new();
        let canonical = self.database().unalias(mime).into_owned();
        visited.insert(canonical.clone());
        queue.push_back(canonical);
        'bfs: while let Some(current) = queue.pop_front() {
            for parent in self.database().direct_parents(&current) {
                if visited.insert(parent.clone()) {
                    ancestors.push(Arc::from(parent.as_str()));
                    if ancestors.len() >= 8 {
                        break 'bfs;
                    }
                    queue.push_back(parent);
                }
            }
        }
        let mut cache = self
            .ancestors()
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cache.len() >= MAX_CACHED_MIME_ANCESTORS {
            cache.clear();
        }
        cache.insert(Box::from(mime), ancestors.clone());
        ancestors
    }

    /// Ordered FreeDesktop Icon Naming Spec candidate names for `mime`, following
    /// Shared MIME-Info (`icons`, `type-subtype`, `subclasses`, `generic-icons`, `type-x-generic`).
    pub(crate) fn mime_icon_candidates(&self, mime: &str) -> Vec<String> {
        mime_icon_candidates_with_database(self.database(), mime)
    }

    /// Bounded 8 KiB content probe for ambiguous or unmatched regular files during
    /// background enrichment. Also preloads the resolved MIME's XML description.
    pub(super) fn probe_content(&self, name: &OsStr, path: &Path) -> Option<ContentType> {
        let detected = probe_content_with_database(self.database(), name, path);
        if let Some(mime) = detected.as_ref().and_then(|c| c.mime.as_deref()) {
            self.descriptions().preload_one(mime);
        }
        detected
    }

    /// Match a file's basename (or already-detected MIME) against expected picker MIME patterns
    /// using the process-wide shared MIME database.
    pub(crate) fn matches_mime_filter<'a>(
        &self,
        name: &OsStr,
        detected_mime: Option<&str>,
        expected: impl IntoIterator<Item = &'a str>,
    ) -> bool {
        matches_mime_filter_with_database(self.database(), name, detected_mime, expected)
    }
}

fn mime_icon_candidates_with_database(db: &MimeDatabase, mime: &str) -> Vec<String> {
    fn push_unique(out: &mut Vec<String>, candidate: String) {
        if !candidate.is_empty() && !out.iter().any(|existing| existing == &candidate) {
            out.push(candidate);
        }
    }

    let canonical = db.unalias(mime).into_owned();
    let mut candidates = Vec::with_capacity(8);

    // 1. Explicit `icons` entry declared for this MIME type (`mime.cache` IconsList / `icons`).
    if let Some(icon) = db.explicit_icon(&canonical) {
        push_unique(&mut candidates, icon);
    }

    // 2. Canonical MIME icon name (`type/subtype` -> `type-subtype`).
    push_unique(&mut candidates, canonical.replace('/', "-"));

    // 3. Breadth-first subclass icons (skipping generic `application/octet-stream` until tail).
    let mut visited = std::collections::HashSet::new();
    let mut queue = std::collections::VecDeque::new();
    visited.insert(canonical.clone());
    queue.push_back(canonical.clone());
    let mut ancestor_count = 0usize;
    while let Some(current) = queue.pop_front() {
        for parent in db.direct_parents(&current) {
            if !visited.insert(parent.clone()) {
                continue;
            }
            if parent != "application/octet-stream" {
                if let Some(icon) = db.explicit_icon(&parent) {
                    push_unique(&mut candidates, icon);
                }
                push_unique(&mut candidates, parent.replace('/', "-"));
            }
            ancestor_count += 1;
            if ancestor_count < 6 {
                queue.push_back(parent);
            }
        }
    }

    // 4. Explicit and inherited `generic-icons` (`mime.cache` GenericIconsList / `generic-icons`).
    if let Some(generic) = db.explicit_generic_icon(&canonical) {
        push_unique(&mut candidates, generic);
    }
    if let Some(generic) = db.inherited_generic_icon(&canonical) {
        push_unique(&mut candidates, generic);
    }

    // 5. Standard `<media-type>-x-generic` fallback (Icon Naming Spec §MIME Types).
    if let Some((top, _)) = canonical.split_once('/')
        && !top.is_empty()
        && top != "inode"
    {
        push_unique(&mut candidates, format!("{top}-x-generic"));
    }

    candidates
}

fn detect_with_database(db: &MimeDatabase, name: &OsStr, path: &Path) -> Option<ContentType> {
    if let Some(xattr_mime) = gds::service::file_tags::read_mime_type(path) {
        let canonical = db.unalias(&xattr_mime);
        return Some(build_from_mime(
            db,
            &canonical,
            Some(name),
            DetectionSource::Xattr,
        ));
    }
    match classify_filename_with_database(db, name) {
        FilenameClassification::Resolved(content) => Some(content),
        FilenameClassification::Ambiguous(fallback) => {
            probe_content_with_database(db, name, path).or(Some(fallback))
        }
        FilenameClassification::Unmatched => probe_content_with_database(db, name, path),
    }
}

fn classify_filename_with_database(db: &MimeDatabase, name: &OsStr) -> FilenameClassification {
    let candidates = db.filename_candidates(&name.to_string_lossy());
    if candidates.is_empty() {
        // Branch C0: zero-I/O Linguist code language fallback (e.g. `.zig`, `.nix`, `Dockerfile`).
        return if let Some(language) = linguist::code_language_for_filename(name) {
            FilenameClassification::Resolved(ContentType::from_linguist(language))
        } else {
            FilenameClassification::Unmatched
        };
    }

    match disambiguation::detect_conflict(db, name, &candidates) {
        ConflictKind::None => {
            // Branch A (unique non-shadowed MIME) or B0 (parent + subclasses collapsed to base).
            let resolved = disambiguation::converge_candidates(db, &candidates);
            FilenameClassification::Resolved(build_from_mime(
                db,
                &resolved,
                Some(name),
                DetectionSource::Filename,
            ))
        }
        ConflictKind::MultiMime | ConflictKind::LinguistShadow => {
            // Branch B1: multi-MIME or binary/XML shadow conflict pending 8 KiB disambiguation.
            let fallback = disambiguation::converge_candidates(db, &candidates);
            FilenameClassification::Ambiguous(build_from_mime(
                db,
                &fallback,
                Some(name),
                DetectionSource::Filename,
            ))
        }
    }
}

fn probe_content_with_database(
    db: &MimeDatabase,
    name: &OsStr,
    path: &Path,
) -> Option<ContentType> {
    if let Some(xattr_mime) = gds::service::file_tags::read_mime_type(path) {
        let canonical = db.unalias(&xattr_mime);
        return Some(build_from_mime(
            db,
            &canonical,
            Some(name),
            DetectionSource::Xattr,
        ));
    }
    let candidates = db.filename_candidates(&name.to_string_lossy());
    if !candidates.is_empty()
        && disambiguation::detect_conflict(db, name, &candidates) != ConflictKind::None
    {
        let header = read_header(path);
        let outcome = disambiguation::resolve_with_header(db, name, &candidates, header.as_deref());
        return Some(match outcome {
            Outcome::Mime { mime, source } => build_from_mime(db, &mime, Some(name), source),
            Outcome::Linguist(LinguistFallback::Code(language)) => {
                ContentType::from_linguist(language)
            }
            Outcome::Linguist(LinguistFallback::Data(language)) => {
                ContentType::from_linguist_data(language)
            }
        });
    }

    // Branch C: unmatched filename — read up to 8 KiB.
    let header = read_header(path)?;
    if header.is_empty() {
        return Some(build_from_mime(
            db,
            "application/x-zerosize",
            Some(name),
            DetectionSource::Heuristic,
        ));
    }
    if let Some((raw_mime, _)) = db.sniff_data(&header) {
        let mime = disambiguation::sanitize_disguised_desktop(name, raw_mime);
        let mime = if is_generic_xml_mime(&mime) {
            refine_xml_mime(db, &header).unwrap_or(mime)
        } else {
            mime
        };
        return Some(build_from_mime(
            db,
            &mime,
            Some(name),
            DetectionSource::Magic,
        ));
    }
    if disambiguation::looks_like_text(&header)
        && let Some(refined) = refine_xml_mime(db, &header)
    {
        return Some(build_from_mime(
            db,
            &refined,
            Some(name),
            DetectionSource::Magic,
        ));
    }
    Some(text_or_binary(&header))
}

fn build_from_mime(
    db: &MimeDatabase,
    mime: &str,
    name: Option<&OsStr>,
    source: DetectionSource,
) -> ContentType {
    let category = category_for_mime(db, mime, name);
    let text_previewable = matches!(category, ContentCategory::Text | ContentCategory::Code)
        || (matches!(
            category,
            ContentCategory::Document | ContentCategory::Shortcut
        ) && db.is_subclass(mime, "text/plain"));
    let interned = match mime {
        "text/plain" => TEXT_PLAIN_MIME.clone(),
        "application/octet-stream" => OCTET_STREAM_MIME.clone(),
        "application/x-zerosize" => ZEROSIZE_MIME.clone(),
        other => Arc::from(other),
    };
    ContentType::from_mime(category, interned, source, text_previewable)
}

/// Stage 2 decision tree: derive `ContentCategory` from `shared-mime-info`
/// (`icons`, `generic-icons`, MIME prefix, `subclasses`), Linguist `Code` refinement,
/// and the minimal last-resort patch table.
fn category_for_mime(db: &MimeDatabase, mime: &str, name: Option<&OsStr>) -> ContentCategory {
    // 0. Desktop launcher / link entry MIME types carry `generic-icon = text-x-generic`
    // in `shared-mime-info` because they are INI text on disk, but semantically belong
    // to the Shortcut/Launcher category (still retaining `text_previewable = true`).
    if matches!(
        mime,
        "application/x-desktop" | "application/x-nautilus-link"
    ) {
        return ContentCategory::Shortcut;
    }

    // 1. Own explicit icon / generic-icon hint in `shared-mime-info`.
    if let Some(category) = db
        .explicit_icon(mime)
        .and_then(|icon| map_generic_icon(&icon, mime, name))
        .or_else(|| {
            db.explicit_generic_icon(mime)
                .and_then(|icon| map_generic_icon(&icon, mime, name))
        })
    {
        return category;
    }

    // 2. Top-level MIME prefix (evaluated before `subclasses` so e.g. `text/x-python`
    // does not inherit `application-x-executable` from its parent list).
    if let Some((top, _)) = mime.split_once('/') {
        match top {
            "image" => return ContentCategory::Image,
            "audio" => return ContentCategory::Audio,
            "video" => return ContentCategory::Video,
            "font" => return ContentCategory::Font,
            "text" => {
                return if linguist::is_code_text(mime, name) {
                    ContentCategory::Code
                } else {
                    ContentCategory::Text
                };
            }
            _ => {}
        }
    }

    // 3. `subclasses` inheritance (parent generic-icon, then `text/plain` subclass).
    if let Some(parent_icon) = db.inherited_generic_icon(mime)
        && let Some(category) = map_generic_icon(&parent_icon, mime, name)
    {
        return category;
    }
    if db.is_subclass(mime, "text/plain") {
        return if linguist::is_code_text(mime, name) {
            ContentCategory::Code
        } else {
            ContentCategory::Text
        };
    }

    // 4. Minimal last-resort patch table.
    if let Some(patched) = formats::patch_category(mime) {
        return patched;
    }

    // 5. Fallback.
    ContentCategory::Binary
}

fn read_header(path: &Path) -> Option<Vec<u8>> {
    gds::persistence::regular_file::read_prefix(
        path,
        HEADER_LEN,
        gds::persistence::regular_file::SymlinkPolicy::Follow,
    )
    .ok()
    .map(|read| read.contents)
}

fn text_or_binary(header: &[u8]) -> ContentType {
    if header.is_empty() || disambiguation::looks_like_text(header) {
        ContentType::from_mime(
            ContentCategory::Text,
            TEXT_PLAIN_MIME.clone(),
            DetectionSource::Heuristic,
            true,
        )
    } else {
        ContentType::from_mime(
            ContentCategory::Binary,
            OCTET_STREAM_MIME.clone(),
            DetectionSource::Heuristic,
            false,
        )
    }
}

fn matches_mime_filter_with_database<'a>(
    db: &MimeDatabase,
    name: &OsStr,
    detected_mime: Option<&str>,
    expected: impl IntoIterator<Item = &'a str>,
) -> bool {
    let resolved: std::borrow::Cow<'_, str> = if let Some(mime) = detected_mime
        .map(|raw| raw.split(';').next().unwrap_or(raw).trim())
        .filter(|essence| essence.contains('/'))
    {
        std::borrow::Cow::Borrowed(mime)
    } else {
        let candidates = db.filename_candidates(&name.to_string_lossy());
        if candidates.is_empty() {
            std::borrow::Cow::Borrowed("application/octet-stream")
        } else {
            std::borrow::Cow::Owned(disambiguation::converge_candidates(db, &candidates))
        }
    };

    expected
        .into_iter()
        .any(|pattern| db.is_subclass(resolved.as_ref(), pattern))
}

fn map_generic_icon(icon: &str, mime: &str, name: Option<&OsStr>) -> Option<ContentCategory> {
    match icon {
        "x-office-document" | "x-office-spreadsheet" | "x-office-presentation" => {
            Some(ContentCategory::Document)
        }
        "package-x-generic" => Some(ContentCategory::Archive),
        "media-optical" | "media-floppy" => Some(ContentCategory::DiskImage),
        "application-x-executable" | "universal-application-bundle" => {
            Some(ContentCategory::Executable)
        }
        "emblem-symbolic-link" => Some(ContentCategory::Shortcut),
        "text-html" | "text-x-script" => {
            if linguist::is_data_format(mime, name) {
                Some(ContentCategory::Text)
            } else {
                Some(ContentCategory::Code)
            }
        }
        "text-x-generic" | "text-x-generic-template" => Some(ContentCategory::Text),
        "image-x-generic" => Some(ContentCategory::Image),
        "audio-x-generic" => Some(ContentCategory::Audio),
        "video-x-generic" => Some(ContentCategory::Video),
        "font-x-generic" => Some(ContentCategory::Font),
        _ => None,
    }
}

fn is_generic_xml_mime(mime: &str) -> bool {
    matches!(mime, "application/xml" | "text/xml")
}

fn refine_xml_mime(db: &MimeDatabase, header: &[u8]) -> Option<String> {
    let root = disambiguation::extract_xml_root_element(header)?;
    db.match_xml_namespace(root.namespace_uri.as_ref(), root.local_name)
}

#[cfg(test)]
mod tests;
