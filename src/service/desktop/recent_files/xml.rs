//! Event-stream XBEL XML serialization and lossless bookmark updates powered by `quick-xml`.

use std::{borrow::Cow, collections::HashSet, io};

use quick_xml::{
    Reader, Writer,
    events::{BytesDecl, BytesStart, BytesText, Event},
};
use roxmltree::Node;

use super::{BOOKMARK_NS, FREEDESKTOP_OWNER, MIME_NS};

pub(super) struct DocumentEnvelope {
    root_start: BytesStart<'static>,
    bookmark_prefix: String,
    mime_prefix: String,
    preserved_children: Vec<String>,
}

impl Default for DocumentEnvelope {
    fn default() -> Self {
        let mut root_start = BytesStart::new("xbel");
        root_start.push_attribute(("version", "1.0"));
        root_start.push_attribute(("xmlns:bookmark", BOOKMARK_NS));
        root_start.push_attribute(("xmlns:mime", MIME_NS));
        Self {
            root_start,
            bookmark_prefix: "bookmark".to_owned(),
            mime_prefix: "mime".to_owned(),
            preserved_children: Vec::new(),
        }
    }
}

impl DocumentEnvelope {
    pub(super) fn from_root(xml: &str, root: Node<'_, '_>) -> Self {
        let root_raw = &xml[root.range()];
        let Some(mut root_start) = read_first_start_tag(root_raw) else {
            return Self::default();
        };

        let mut used_prefixes: HashSet<String> = root
            .descendants()
            .flat_map(|node| node.namespaces())
            .filter_map(|ns| ns.name().map(str::to_owned))
            .collect();
        let bookmark_prefix = ensure_namespace_prefix(
            &mut root_start,
            root,
            &mut used_prefixes,
            BOOKMARK_NS,
            "bookmark",
            "gdsbookmark",
        );
        let mime_prefix = ensure_namespace_prefix(
            &mut root_start,
            root,
            &mut used_prefixes,
            MIME_NS,
            "mime",
            "gdsmime",
        );

        let preserved_children = root
            .children()
            .filter(|child| {
                child.is_comment() || (child.is_element() && child.tag_name().name() != "bookmark")
            })
            .map(|child| xml[child.range()].trim().to_owned())
            .collect();

        Self {
            root_start,
            bookmark_prefix,
            mime_prefix,
            preserved_children,
        }
    }
}

fn read_first_start_tag(xml_fragment: &str) -> Option<BytesStart<'static>> {
    let mut reader = Reader::from_str(xml_fragment);
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag) | Event::Empty(tag) => return Some(tag.into_owned()),
            Event::Eof => return None,
            _ => {}
        }
    }
}

fn allocate_unused_prefix(used: &HashSet<String>, preferred: &str, fallback: &str) -> String {
    if !used.contains(preferred) {
        return preferred.to_owned();
    }
    if !used.contains(fallback) {
        return fallback.to_owned();
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{fallback}{suffix}");
        if !used.contains(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

fn ensure_namespace_prefix(
    root_start: &mut BytesStart<'static>,
    root: Node<'_, '_>,
    used_prefixes: &mut HashSet<String>,
    target_uri: &str,
    preferred: &str,
    fallback: &str,
) -> String {
    if let Some(existing) = root
        .namespaces()
        .find(|ns| {
            ns.uri() == target_uri
                && ns.name().is_some_and(|name| {
                    !name.is_empty() && root.lookup_namespace_uri(Some(name)) == Some(target_uri)
                })
        })
        .and_then(|ns| ns.name())
    {
        return existing.to_owned();
    }
    let prefix = allocate_unused_prefix(used_prefixes, preferred, fallback);
    used_prefixes.insert(prefix.clone());
    let attr_name = format!("xmlns:{prefix}");
    root_start.push_attribute((attr_name.as_str(), target_uri));
    prefix
}

fn write_raw_text(writer: &mut Writer<Vec<u8>>, text: &str) -> io::Result<()> {
    writer.write_event(Event::Text(BytesText::from_escaped(text)))
}

fn copy_xml_fragment(writer: &mut Writer<Vec<u8>>, fragment: &str) -> io::Result<()> {
    let mut reader = Reader::from_str(fragment);
    loop {
        match reader
            .read_event()
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?
        {
            Event::Eof => return Ok(()),
            event => writer.write_event(event)?,
        }
    }
}

pub(super) fn render_xbel(envelope: &DocumentEnvelope, bookmarks: &[String]) -> io::Result<String> {
    let mut writer = Writer::new(Vec::new());
    writer.write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))?;
    write_raw_text(&mut writer, "\n")?;
    writer.write_event(Event::Start(envelope.root_start.borrow()))?;
    write_raw_text(&mut writer, "\n")?;
    for child in &envelope.preserved_children {
        write_raw_text(&mut writer, "  ")?;
        copy_xml_fragment(&mut writer, child)?;
        write_raw_text(&mut writer, "\n")?;
    }
    for raw in bookmarks {
        write_raw_text(&mut writer, "  ")?;
        copy_xml_fragment(&mut writer, raw.trim())?;
        write_raw_text(&mut writer, "\n")?;
    }
    writer.write_event(Event::End(envelope.root_start.to_end()))?;
    write_raw_text(&mut writer, "\n")?;
    String::from_utf8(writer.into_inner())
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

struct ApplicationRecord<'a> {
    app_name: &'a str,
    exec: &'a str,
    timestamp: &'a str,
}

struct ScopedPrefix {
    prefix: String,
    xmlns_uri: Option<&'static str>,
}

impl ScopedPrefix {
    fn borrowed(prefix: &str) -> Self {
        Self {
            prefix: prefix.to_owned(),
            xmlns_uri: None,
        }
    }

    fn apply_decl(&self, tag: &mut BytesStart<'_>) {
        if let Some(uri) = self.xmlns_uri {
            let attr = format!("xmlns:{}", self.prefix);
            tag.push_attribute((attr.as_str(), uri));
        }
    }
}

fn push_sanitized_attr(tag: &mut BytesStart<'_>, name: &str, value: &str) {
    let clean = sanitize_xml10(value);
    tag.push_attribute((name, clean.as_ref()));
}

fn write_application_tag(
    writer: &mut Writer<Vec<u8>>,
    bm: &ScopedPrefix,
    record: &ApplicationRecord<'_>,
    count: u64,
) -> io::Result<()> {
    let tag_name = format!("{}:application", bm.prefix);
    let mut tag = BytesStart::new(tag_name.as_str());
    bm.apply_decl(&mut tag);
    push_sanitized_attr(&mut tag, "name", record.app_name);
    push_sanitized_attr(&mut tag, "exec", record.exec);
    push_sanitized_attr(&mut tag, "modified", record.timestamp);
    let count_str = count.to_string();
    tag.push_attribute(("count", count_str.as_str()));
    writer.write_event(Event::Empty(tag))
}

fn write_applications_block(
    writer: &mut Writer<Vec<u8>>,
    bm: &ScopedPrefix,
    record: &ApplicationRecord<'_>,
) -> io::Result<()> {
    let tag_name = format!("{}:applications", bm.prefix);
    let mut start = BytesStart::new(tag_name.as_str());
    bm.apply_decl(&mut start);
    let end = start.to_end().into_owned();
    writer.write_event(Event::Start(start))?;
    write_raw_text(writer, "\n          ")?;
    let inner_bm = ScopedPrefix::borrowed(&bm.prefix);
    write_application_tag(writer, &inner_bm, record, 1)?;
    write_raw_text(writer, "\n        ")?;
    writer.write_event(Event::End(end))
}

fn write_mime_type_tag(
    writer: &mut Writer<Vec<u8>>,
    mime_ns: &ScopedPrefix,
    mime: &str,
) -> io::Result<()> {
    let tag_name = format!("{}:mime-type", mime_ns.prefix);
    let mut tag = BytesStart::new(tag_name.as_str());
    mime_ns.apply_decl(&mut tag);
    push_sanitized_attr(&mut tag, "type", mime);
    writer.write_event(Event::Empty(tag))
}

fn write_metadata_block(
    writer: &mut Writer<Vec<u8>>,
    bm: &ScopedPrefix,
    mime_ns: &ScopedPrefix,
    mime: &str,
    record: &ApplicationRecord<'_>,
) -> io::Result<()> {
    let mut start = BytesStart::new("metadata");
    start.push_attribute(("owner", FREEDESKTOP_OWNER));
    let end = start.to_end().into_owned();
    writer.write_event(Event::Start(start))?;
    write_raw_text(writer, "\n        ")?;
    write_mime_type_tag(writer, mime_ns, mime)?;
    write_raw_text(writer, "\n        ")?;
    write_applications_block(writer, bm, record)?;
    write_raw_text(writer, "\n      ")?;
    writer.write_event(Event::End(end))
}

fn write_info_block(
    writer: &mut Writer<Vec<u8>>,
    bm: &ScopedPrefix,
    mime_ns: &ScopedPrefix,
    mime: &str,
    record: &ApplicationRecord<'_>,
) -> io::Result<()> {
    let start = BytesStart::new("info");
    let end = start.to_end().into_owned();
    writer.write_event(Event::Start(start))?;
    write_raw_text(writer, "\n      ")?;
    write_metadata_block(writer, bm, mime_ns, mime, record)?;
    write_raw_text(writer, "\n    ")?;
    writer.write_event(Event::End(end))
}

pub(super) fn build_new_bookmark(
    envelope: &DocumentEnvelope,
    uri: &str,
    mime: &str,
    app_name: &str,
    exec: &str,
    timestamp: &str,
) -> io::Result<String> {
    let mut writer = Writer::new(Vec::new());
    let mut start = BytesStart::new("bookmark");
    push_sanitized_attr(&mut start, "href", uri);
    push_sanitized_attr(&mut start, "added", timestamp);
    push_sanitized_attr(&mut start, "modified", timestamp);
    push_sanitized_attr(&mut start, "visited", timestamp);
    let end = start.to_end().into_owned();

    let bm = ScopedPrefix::borrowed(&envelope.bookmark_prefix);
    let mime_ns = ScopedPrefix::borrowed(&envelope.mime_prefix);
    let record = ApplicationRecord {
        app_name,
        exec,
        timestamp,
    };

    writer.write_event(Event::Start(start))?;
    write_raw_text(&mut writer, "\n    ")?;
    write_info_block(&mut writer, &bm, &mime_ns, mime, &record)?;
    write_raw_text(&mut writer, "\n  ")?;
    writer.write_event(Event::End(end))?;

    String::from_utf8(writer.into_inner())
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

fn resolve_scoped_prefix(
    node: Node<'_, '_>,
    target_uri: &'static str,
    envelope_prefix: &str,
    fallback_base: &str,
) -> ScopedPrefix {
    if let Some(existing) = node
        .namespaces()
        .filter_map(|ns| {
            ns.name()
                .filter(|name| !name.is_empty() && ns.uri() == target_uri)
        })
        .find(|&prefix| node.lookup_namespace_uri(Some(prefix)) == Some(target_uri))
    {
        return ScopedPrefix::borrowed(existing);
    }
    if node
        .lookup_namespace_uri(Some(envelope_prefix))
        .is_none_or(|uri| uri == target_uri)
    {
        return ScopedPrefix::borrowed(envelope_prefix);
    }
    let used: HashSet<String> = node
        .namespaces()
        .filter_map(|ns| ns.name().map(str::to_owned))
        .collect();
    let prefix = allocate_unused_prefix(&used, fallback_base, fallback_base);
    ScopedPrefix {
        prefix,
        xmlns_uri: Some(target_uri),
    }
}

enum BookmarkEdit {
    ReplaceApplication {
        target_start: usize,
        bm: ScopedPrefix,
        count: u64,
    },
    AppendApplication {
        parent_start: usize,
        bm: ScopedPrefix,
    },
    AppendMetadataChildren {
        parent_start: usize,
        bm: ScopedPrefix,
        missing_mime: Option<ScopedPrefix>,
    },
    AppendMetadata {
        parent_start: usize,
        bm: ScopedPrefix,
        mime_ns: ScopedPrefix,
    },
    AppendInfo {
        parent_start: usize,
        bm: ScopedPrefix,
        mime_ns: ScopedPrefix,
    },
}

impl BookmarkEdit {
    fn append_parent_start(&self) -> Option<usize> {
        match *self {
            Self::ReplaceApplication { .. } => None,
            Self::AppendApplication { parent_start, .. }
            | Self::AppendMetadataChildren { parent_start, .. }
            | Self::AppendMetadata { parent_start, .. }
            | Self::AppendInfo { parent_start, .. } => Some(parent_start),
        }
    }

    fn write_payload(
        &self,
        writer: &mut Writer<Vec<u8>>,
        mime: &str,
        record: &ApplicationRecord<'_>,
    ) -> io::Result<()> {
        match self {
            Self::ReplaceApplication { bm, count, .. } => {
                write_application_tag(writer, bm, record, *count)
            }
            Self::AppendApplication { bm, .. } => {
                write_raw_text(writer, "  ")?;
                write_application_tag(writer, bm, record, 1)?;
                write_raw_text(writer, "\n        ")
            }
            Self::AppendMetadataChildren {
                bm, missing_mime, ..
            } => {
                if let Some(mime_ns) = missing_mime {
                    write_raw_text(writer, "  ")?;
                    write_mime_type_tag(writer, mime_ns, mime)?;
                    write_raw_text(writer, "\n      ")?;
                }
                write_raw_text(writer, "  ")?;
                write_applications_block(writer, bm, record)?;
                write_raw_text(writer, "\n      ")
            }
            Self::AppendMetadata { bm, mime_ns, .. } => {
                write_raw_text(writer, "  ")?;
                write_metadata_block(writer, bm, mime_ns, mime, record)?;
                write_raw_text(writer, "\n    ")
            }
            Self::AppendInfo { bm, mime_ns, .. } => {
                write_raw_text(writer, "  ")?;
                write_info_block(writer, bm, mime_ns, mime, record)?;
                write_raw_text(writer, "\n  ")
            }
        }
    }
}

fn plan_bookmark_edit(
    bookmark: Node<'_, '_>,
    envelope: &DocumentEnvelope,
    app_name: &str,
) -> BookmarkEdit {
    let base = bookmark.range().start;
    if let Some(apps_node) = find_bookmark_applications(bookmark) {
        let bm = resolve_scoped_prefix(
            apps_node,
            BOOKMARK_NS,
            &envelope.bookmark_prefix,
            "gdsbookmark",
        );
        let existing_app = apps_node.children().find(|child| {
            child.is_element()
                && child.tag_name().name() == "application"
                && child.tag_name().namespace() == Some(BOOKMARK_NS)
                && child.attribute("name") == Some(app_name)
        });
        if let Some(app_node) = existing_app {
            let count = app_node
                .attribute("count")
                .and_then(|c| c.parse::<u64>().ok())
                .unwrap_or(0)
                .saturating_add(1);
            return BookmarkEdit::ReplaceApplication {
                target_start: app_node.range().start - base,
                bm,
                count,
            };
        }
        return BookmarkEdit::AppendApplication {
            parent_start: apps_node.range().start - base,
            bm,
        };
    }

    if let Some(meta_node) = find_freedesktop_metadata(bookmark) {
        let bm = resolve_scoped_prefix(
            meta_node,
            BOOKMARK_NS,
            &envelope.bookmark_prefix,
            "gdsbookmark",
        );
        let missing_mime = bookmark_mime_type(bookmark)
            .is_none()
            .then(|| resolve_scoped_prefix(meta_node, MIME_NS, &envelope.mime_prefix, "gdsmime"));
        return BookmarkEdit::AppendMetadataChildren {
            parent_start: meta_node.range().start - base,
            bm,
            missing_mime,
        };
    }

    if let Some(info_node) = find_info(bookmark) {
        let bm = resolve_scoped_prefix(
            info_node,
            BOOKMARK_NS,
            &envelope.bookmark_prefix,
            "gdsbookmark",
        );
        let mime_ns = resolve_scoped_prefix(info_node, MIME_NS, &envelope.mime_prefix, "gdsmime");
        return BookmarkEdit::AppendMetadata {
            parent_start: info_node.range().start - base,
            bm,
            mime_ns,
        };
    }

    let bm = resolve_scoped_prefix(
        bookmark,
        BOOKMARK_NS,
        &envelope.bookmark_prefix,
        "gdsbookmark",
    );
    let mime_ns = resolve_scoped_prefix(bookmark, MIME_NS, &envelope.mime_prefix, "gdsmime");
    BookmarkEdit::AppendInfo {
        parent_start: 0,
        bm,
        mime_ns,
    }
}

fn rebuild_bookmark_start(
    orig: &BytesStart<'_>,
    timestamp: &str,
) -> io::Result<BytesStart<'static>> {
    let orig_name = orig.name();
    let tag_name = std::str::from_utf8(orig_name.as_ref())
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let mut out = BytesStart::new(tag_name.to_owned());
    let mut saw_added = false;
    for attr in orig.attributes() {
        let attr = attr.map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let key = attr.key.as_ref();
        if key == b"modified" || key == b"visited" {
            continue;
        }
        if key == b"added" {
            saw_added = true;
        }
        // Preserve existing attributes (including scoped xmlns:* and prefixed attributes)
        // with their already-escaped raw bytes verbatim.
        out.push_attribute((key, attr.value.as_ref()));
    }
    if !saw_added {
        push_sanitized_attr(&mut out, "added", timestamp);
    }
    push_sanitized_attr(&mut out, "modified", timestamp);
    push_sanitized_attr(&mut out, "visited", timestamp);
    Ok(out)
}

pub(super) fn update_existing_bookmark(
    xml: &str,
    bookmark: Node<'_, '_>,
    envelope: &DocumentEnvelope,
    mime: &str,
    app_name: &str,
    exec: &str,
    timestamp: &str,
) -> io::Result<String> {
    let raw = &xml[bookmark.range()];
    let edit = plan_bookmark_edit(bookmark, envelope, app_name);
    let record = ApplicationRecord {
        app_name,
        exec,
        timestamp,
    };

    let mut reader = Reader::from_str(raw);
    let mut writer = Writer::new(Vec::new());
    let mut depth = 0usize;
    let mut skip_until_depth: Option<usize> = None;
    let mut append_at_depth: Option<usize> = None;

    loop {
        let event_start = usize::try_from(reader.buffer_position()).unwrap_or(usize::MAX);
        let event = reader
            .read_event()
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        match event {
            Event::Eof => break,
            Event::Start(tag) => {
                let cur_depth = depth;
                depth += 1;
                if skip_until_depth.is_some() {
                    continue;
                }
                if matches!(edit, BookmarkEdit::ReplaceApplication { target_start, .. } if event_start == target_start)
                {
                    skip_until_depth = Some(cur_depth);
                    edit.write_payload(&mut writer, mime, &record)?;
                    continue;
                }
                let start_tag = if cur_depth == 0 {
                    rebuild_bookmark_start(&tag, timestamp)?
                } else {
                    tag.into_owned()
                };
                writer.write_event(Event::Start(start_tag))?;
                if edit.append_parent_start() == Some(event_start) {
                    append_at_depth = Some(cur_depth);
                }
            }
            Event::Empty(tag) => {
                if skip_until_depth.is_some() {
                    continue;
                }
                if matches!(edit, BookmarkEdit::ReplaceApplication { target_start, .. } if event_start == target_start)
                {
                    edit.write_payload(&mut writer, mime, &record)?;
                    continue;
                }
                if edit.append_parent_start() == Some(event_start) {
                    let start_tag = if depth == 0 {
                        rebuild_bookmark_start(&tag, timestamp)?
                    } else {
                        tag.into_owned()
                    };
                    let end_tag = start_tag.to_end().into_owned();
                    writer.write_event(Event::Start(start_tag))?;
                    write_raw_text(&mut writer, "\n    ")?;
                    edit.write_payload(&mut writer, mime, &record)?;
                    writer.write_event(Event::End(end_tag))?;
                } else if depth == 0 {
                    let start_tag = rebuild_bookmark_start(&tag, timestamp)?;
                    writer.write_event(Event::Empty(start_tag))?;
                } else {
                    writer.write_event(Event::Empty(tag))?;
                }
            }
            Event::End(tag) => {
                depth = depth.saturating_sub(1);
                if let Some(skip_depth) = skip_until_depth {
                    if depth == skip_depth {
                        skip_until_depth = None;
                    }
                    continue;
                }
                if append_at_depth == Some(depth) {
                    append_at_depth = None;
                    edit.write_payload(&mut writer, mime, &record)?;
                }
                writer.write_event(Event::End(tag))?;
            }
            other => {
                if skip_until_depth.is_none() {
                    writer.write_event(other)?;
                }
            }
        }
    }

    String::from_utf8(writer.into_inner())
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

fn find_info<'a, 'd>(bookmark: Node<'a, 'd>) -> Option<Node<'a, 'd>> {
    bookmark
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "info")
}

fn find_freedesktop_metadata<'a, 'd>(bookmark: Node<'a, 'd>) -> Option<Node<'a, 'd>> {
    let info = find_info(bookmark)?;
    info.children().find(|child| {
        child.is_element()
            && child.tag_name().name() == "metadata"
            && child.attribute("owner") == Some(FREEDESKTOP_OWNER)
    })
}

fn find_bookmark_applications<'a, 'd>(bookmark: Node<'a, 'd>) -> Option<Node<'a, 'd>> {
    let metadata = find_freedesktop_metadata(bookmark)?;
    metadata.children().find(|child| {
        child.is_element()
            && child.tag_name().name() == "applications"
            && child.tag_name().namespace() == Some(BOOKMARK_NS)
    })
}

pub(super) fn is_private_bookmark(bookmark: Node<'_, '_>) -> bool {
    find_freedesktop_metadata(bookmark).is_some_and(|metadata| {
        metadata.children().any(|child| {
            child.is_element()
                && child.tag_name().name() == "private"
                && child.tag_name().namespace() == Some(BOOKMARK_NS)
        })
    })
}

pub(super) fn bookmark_mime_type<'a>(bookmark: Node<'a, '_>) -> Option<&'a str> {
    let metadata = find_freedesktop_metadata(bookmark)?;
    metadata
        .children()
        .find(|child| {
            child.is_element()
                && child.tag_name().name() == "mime-type"
                && child.tag_name().namespace() == Some(MIME_NS)
        })
        .and_then(|node| node.attribute("type"))
}

fn is_illegal_xml10_char(ch: char) -> bool {
    // XML 1.0 forbids C0 controls other than HT/LF/CR and non-characters U+FFFE/U+FFFF.
    matches!(
        ch,
        '\x00'..='\x08' | '\x0B' | '\x0C' | '\x0E'..='\x1F' | '\u{FFFE}' | '\u{FFFF}'
    )
}

fn sanitize_xml10(value: &str) -> Cow<'_, str> {
    if !value.chars().any(is_illegal_xml10_char) {
        return Cow::Borrowed(value);
    }
    Cow::Owned(
        value
            .chars()
            .filter(|&ch| !is_illegal_xml10_char(ch))
            .collect(),
    )
}

#[cfg(test)]
pub(super) fn escape_xml_attr(value: &str) -> String {
    quick_xml::escape::escape(sanitize_xml10(value)).into_owned()
}
