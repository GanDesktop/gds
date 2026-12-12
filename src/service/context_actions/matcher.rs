//! Pure zero-I/O context-menu predicate matching.

use std::{ffi::OsStr, path::Path};

use crate::service::desktop::mime::MimeDatabase;

use super::model::{Capabilities, EntryKindFilter, PatternList, Predicate, TargetSurface};

/// In-memory summary of one selected file/folder passed to the zero-I/O matcher.
#[derive(Clone, Debug)]
pub struct TargetItem<'a> {
    pub path: Option<&'a Path>,
    pub uri: &'a str,
    pub scheme: &'a str,
    pub file_name: &'a OsStr,
    pub parent_dir: Option<&'a Path>,
    pub kind: EntryKindFilter,
    pub mime: &'a str,
    pub capabilities: Capabilities,
}

/// Snapshot of the current right-click target (either selected rows or directory background).
#[derive(Clone, Debug)]
pub struct SelectionContext<'a> {
    pub surface: TargetSurface,
    pub current_dir: Option<&'a Path>,
    pub current_dir_uri: Option<&'a str>,
    pub current_dir_scheme: &'a str,
    pub current_dir_capabilities: Capabilities,
    pub items: &'a [TargetItem<'a>],
    pub locales: &'a [String],
}

/// Match `pred` against `ctx` using `mime_db` without performing any filesystem I/O.
#[must_use]
pub fn matches_predicate(
    pred: &Predicate,
    ctx: &SelectionContext<'_>,
    mime_db: &MimeDatabase,
) -> bool {
    let surface_ok = matches!(
        (pred.surface, ctx.surface),
        (TargetSurface::Both, _)
            | (TargetSurface::Selection, TargetSurface::Selection)
            | (TargetSurface::Background, TargetSurface::Background)
    );
    if !surface_ok {
        return false;
    }

    if ctx.surface == TargetSurface::Selection && !pred.selection.matches(ctx.items.len()) {
        return false;
    }

    if ctx.surface == TargetSurface::Background {
        if !matches_scheme_list(&pred.schemes, ctx.current_dir_scheme) {
            return false;
        }
        if !pred.folders.is_empty() {
            let Some(dir) = ctx.current_dir else {
                return false;
            };
            if !pred.folders.matches_path(dir) {
                return false;
            }
        }
        if !ctx.current_dir_capabilities.matches_all(&pred.capabilities) {
            return false;
        }
        if !pred.mime_types.is_empty()
            && !matches_mime_list(
                &pred.mime_types,
                "inode/directory",
                EntryKindFilter::Directory,
                mime_db,
            )
        {
            return false;
        }
        if !pred.kinds.is_empty()
            && !pred
                .kinds
                .iter()
                .any(|k| matches!(k, EntryKindFilter::Any | EntryKindFilter::Directory))
        {
            return false;
        }
        if !pred.extensions.is_empty() || !pred.basenames.is_empty() {
            return false;
        }
        return true;
    }

    // Selection surface: every selected item must pass every declared constraint.
    if ctx.items.is_empty() {
        return pred.schemes.is_empty()
            && pred.kinds.is_empty()
            && pred.mime_types.is_empty()
            && pred.extensions.is_empty()
            && pred.basenames.is_empty()
            && pred.folders.is_empty()
            && pred.capabilities.is_empty();
    }

    ctx.items
        .iter()
        .all(|item| item_matches_predicate(item, pred, mime_db))
}

fn item_matches_predicate(item: &TargetItem<'_>, pred: &Predicate, mime_db: &MimeDatabase) -> bool {
    if !matches_scheme_list(&pred.schemes, item.scheme) {
        return false;
    }
    if !pred.kinds.is_empty()
        && !pred
            .kinds
            .iter()
            .any(|wanted| *wanted == EntryKindFilter::Any || *wanted == item.kind)
    {
        return false;
    }
    if !pred.mime_types.is_empty()
        && !matches_mime_list(&pred.mime_types, item.mime, item.kind, mime_db)
    {
        return false;
    }
    if !pred.extensions.is_empty() {
        let ext = Path::new(item.file_name)
            .extension()
            .and_then(OsStr::to_str)
            .map(str::to_ascii_lowercase);
        if !matches_extension_list(&pred.extensions, ext.as_deref()) {
            return false;
        }
    }
    if !pred.basenames.is_empty() && !pred.basenames.matches_path(Path::new(item.file_name)) {
        return false;
    }
    if !pred.folders.is_empty() {
        let Some(parent) = item.parent_dir else {
            return false;
        };
        if !pred.folders.matches_path(parent) {
            return false;
        }
    }
    item.capabilities.matches_all(&pred.capabilities)
}

fn matches_scheme_list(list: &PatternList, scheme: &str) -> bool {
    let lower = scheme.to_ascii_lowercase();
    if list
        .exclude
        .iter()
        .any(|rule| rule == "*" || rule == &lower)
    {
        return false;
    }
    if list.include.is_empty() {
        return true;
    }
    list.include
        .iter()
        .any(|rule| rule == "*" || rule == &lower)
}

fn matches_extension_list(list: &PatternList, ext: Option<&str>) -> bool {
    if let Some(ext) = ext
        && list.exclude.iter().any(|rule| rule == "*" || rule == ext)
    {
        return false;
    }
    if list.include.is_empty() {
        return true;
    }
    let Some(ext) = ext else {
        return false;
    };
    list.include.iter().any(|rule| rule == "*" || rule == ext)
}

fn matches_mime_list(
    list: &PatternList,
    item_mime: &str,
    kind: EntryKindFilter,
    mime_db: &MimeDatabase,
) -> bool {
    if list
        .exclude
        .iter()
        .any(|rule| matches_single_mime(rule, item_mime, kind, mime_db))
    {
        return false;
    }
    if list.include.is_empty() {
        return true;
    }
    list.include
        .iter()
        .any(|rule| matches_single_mime(rule, item_mime, kind, mime_db))
}

fn matches_single_mime(
    rule: &str,
    item_mime: &str,
    kind: EntryKindFilter,
    mime_db: &MimeDatabase,
) -> bool {
    match rule {
        "*" | "*/*" | "all/all" => true,
        "all/allfiles" => kind != EntryKindFilter::Directory && item_mime != "inode/directory",
        other => mime_db.is_subclass(item_mime, other),
    }
}
