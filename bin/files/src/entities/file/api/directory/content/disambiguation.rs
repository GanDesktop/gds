//! Unified filename conflict detection and bounded 8 KiB structural disambiguation.
//!
//! Handles two general conflict patterns without ad-hoc extension special cases:
//!
//! 1. **Multi-MIME filename conflicts (Pattern 1):** `shared-mime-info` yields
//!    multiple unrelated canonical MIME candidates (e.g. `.ogg`, `.ts`, `.smi`,
//!    `.dot`, `.otf`). Disambiguation combines `magic` matching with structural
//!    validation (text vs binary AND `application/xml` subclass checks).
//! 2. **Legacy binary/XML shadow conflicts (Pattern 2):** `shared-mime-info`
//!    yields a single legacy binary or XML format (e.g. `.tsx` -> Tiled XML,
//!    `.mts` -> `video/mp2t`, `.mdx` -> Sega 32X ROM, `go.mod` -> `audio/x-mod`,
//!    `.sml` -> SMIL XML) that shadows a modern Linguist plain-text/code format.
//!
//! When content probing is disabled or the file is unreadable/empty, conflicts
//! fall back deterministically without disk I/O.

use std::{borrow::Cow, ffi::OsStr};

use super::{
    DetectionSource, MimeDatabase,
    linguist::{self, LinguistFallback},
};

/// High-confidence magic threshold from the XDG Shared MIME-info specification.
const HIGH_CONFIDENCE_MAGIC: u32 = 80;

/// Zero-I/O conflict classification for `shared-mime-info` filename candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConflictKind {
    /// No conflict: filename result resolves on the zero-I/O fast path.
    None,
    /// Multiple unrelated `shared-mime-info` candidates (e.g. `.ogg`, `.ts`, `.dot`).
    MultiMime,
    /// Single binary or XML `shared-mime-info` match shadowed by a Linguist text/code format
    /// (e.g. `.tsx`, `.mts`, `.mdx`, `go.mod`, `.sml`).
    LinguistShadow,
}

/// Outcome of disambiguating filename candidates against an 8 KiB file header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outcome {
    Mime {
        mime: String,
        source: DetectionSource,
    },
    Linguist(LinguistFallback),
}

/// Inspect `candidates` (from `shared-mime-info`) and `name` purely in memory
/// to decide whether bounded 8 KiB content disambiguation is warranted.
pub(super) fn detect_conflict(
    db: &MimeDatabase,
    name: &OsStr,
    candidates: &[String],
) -> ConflictKind {
    match candidates.len() {
        0 => ConflictKind::None,
        1 => {
            if is_shadowed_by_linguist(db, name, &candidates[0]) {
                ConflictKind::LinguistShadow
            } else {
                ConflictKind::None
            }
        }
        _ => {
            if db.common_superclass(candidates).is_some() {
                ConflictKind::None
            } else {
                ConflictKind::MultiMime
            }
        }
    }
}

/// Disambiguate `candidates` using up to 8 KiB of file `header` bytes.
///
/// Handles both [`ConflictKind::MultiMime`] and [`ConflictKind::LinguistShadow`]
/// through one unified magic + structural validation pipeline:
/// 1. Empty/missing headers fall back deterministically to `candidates`.
/// 2. Magic signatures matching a candidate (or its subclass), or high-confidence
///    magic (`>= 80`), resolve immediately; container magic narrows candidates.
/// 3. Structural filtering validates binary vs text (`text/plain` subclass) AND
///    XML structure (`application/xml` subclass requires XML-like leading bytes).
/// 4. If all system candidates fail structural validation on plain-text bytes,
///    adopt a matching Linguist text/code language (e.g. TypeScript for non-XML
///    `.ts`, TSX for non-XML `.tsx`, MDX for plain-text `.mdx`, Go Module for
///    plain-text `go.mod`).
pub(super) fn resolve_with_header(
    db: &MimeDatabase,
    name: &OsStr,
    candidates: &[String],
    header: Option<&[u8]>,
) -> Outcome {
    let Some(header) = header.filter(|bytes| !bytes.is_empty()) else {
        return Outcome::Mime {
            mime: converge_candidates(db, candidates),
            source: DetectionSource::Filename,
        };
    };

    let mut narrowed: Vec<String> = candidates.to_vec();
    if let Some((raw_mime, priority)) = db.sniff_data(header) {
        let sniffed = sanitize_disguised_desktop(name, raw_mime);
        if candidates.iter().any(|cand| db.is_subclass(&sniffed, cand)) {
            return Outcome::Mime {
                mime: sniffed,
                source: DetectionSource::Magic,
            };
        }
        if priority >= HIGH_CONFIDENCE_MAGIC {
            return Outcome::Mime {
                mime: sniffed,
                source: DetectionSource::Magic,
            };
        }
        let sub_matches: Vec<String> = candidates
            .iter()
            .filter(|cand| db.is_subclass(cand, &sniffed))
            .cloned()
            .collect();
        if sub_matches.len() == 1 {
            return Outcome::Mime {
                mime: sub_matches[0].clone(),
                source: DetectionSource::Magic,
            };
        }
        if !sub_matches.is_empty() {
            narrowed = sub_matches;
        }
    }

    let is_text = looks_like_text(header);
    let is_xml = is_text && looks_like_xml(header);

    let structurally_valid: Vec<String> = narrowed
        .iter()
        .filter(|cand| candidate_matches_structure(db, cand, is_text, is_xml))
        .cloned()
        .collect();

    if structurally_valid.len() == 1 {
        return Outcome::Mime {
            mime: structurally_valid[0].clone(),
            source: DetectionSource::Filename,
        };
    }
    if structurally_valid.len() > 1 {
        return Outcome::Mime {
            mime: converge_candidates(db, &structurally_valid),
            source: DetectionSource::Filename,
        };
    }

    // All `shared-mime-info` candidates failed structural validation (for example,
    // non-XML TypeScript `.ts`, non-XML React `.tsx`, plain-text `.mts`/`.mdx`,
    // or plain-text `go.mod`): adopt Linguist's text/code fallback when available.
    if is_text && let Some(fallback) = linguist::disambiguation_fallback(name) {
        return Outcome::Linguist(fallback);
    }

    Outcome::Mime {
        mime: converge_candidates(db, &narrowed),
        source: DetectionSource::Filename,
    }
}

/// Deterministic fallback convergence when probing is disabled, unreadable, or
/// leaves multiple structurally valid candidates.
pub(super) fn converge_candidates(db: &MimeDatabase, candidates: &[String]) -> String {
    if let Some(base) = db.common_superclass(candidates) {
        return base;
    }
    if let Some(parent) = db.shared_parent(candidates) {
        return parent;
    }
    candidates
        .iter()
        .find(|mime| db.explicit_generic_icon(mime).is_some())
        .or_else(|| candidates.first())
        .cloned()
        .unwrap_or_else(|| "application/octet-stream".to_owned())
}

/// GIO/XDG security rule: never sniff `application/x-desktop` from file contents
/// when the filename does not end with `.desktop`.
pub(super) fn sanitize_disguised_desktop(name: &OsStr, mime: String) -> String {
    if mime == "application/x-desktop"
        && !name
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(".desktop")
    {
        "text/plain".to_owned()
    } else {
        mime
    }
}

/// Heuristic deciding whether a bounded header sample looks like human-readable text.
pub(super) fn looks_like_text(bytes: &[u8]) -> bool {
    if bytes.contains(&0) {
        return false;
    }
    match std::str::from_utf8(bytes) {
        Ok(_) => true,
        Err(error) => {
            // A multi-byte sequence cut off by the read limit is still text.
            if error.valid_up_to() + 3 >= bytes.len() {
                return true;
            }
            let control = bytes
                .iter()
                .copied()
                .filter(|byte| {
                    byte.is_ascii_control()
                        && !matches!(byte, b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
                })
                .count();
            control * 100 <= bytes.len()
        }
    }
}

/// Root XML opening element metadata extracted from a bounded header buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct XmlRootElement<'a> {
    pub(super) namespace_uri: Cow<'a, str>,
    pub(super) local_name: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum XmlPrefix<'a> {
    NotXml,
    PrologOnly,
    Root(XmlRootElement<'a>),
}

/// Extract the root XML opening tag's `(namespace_uri, local_name)` from a
/// bounded (possibly truncated) header buffer without requiring a complete
/// XML document.
pub(super) fn extract_xml_root_element(bytes: &[u8]) -> Option<XmlRootElement<'_>> {
    match scan_xml_prefix(bytes) {
        XmlPrefix::Root(root) => Some(root),
        XmlPrefix::PrologOnly | XmlPrefix::NotXml => None,
    }
}

/// Lightweight structural check for whether text bytes begin like an XML document
/// (`<?xml`, `<!DOCTYPE`, or a well-formed root element `<Name...>`), skipping
/// optional UTF-8 BOM, XML whitespace, processing instructions, and comments.
pub(super) fn looks_like_xml(bytes: &[u8]) -> bool {
    !matches!(scan_xml_prefix(bytes), XmlPrefix::NotXml)
}

/// Shared XML prefix scanner handling UTF-8 BOM, XML whitespace, processing
/// instructions, comments, `<!DOCTYPE ...>` with internal subsets, Unicode XML
/// tag/attribute names, and truncated 8 KiB headers.
fn scan_xml_prefix(bytes: &[u8]) -> XmlPrefix<'_> {
    let (text, allow_truncated_tag) = match std::str::from_utf8(bytes) {
        Ok(valid) => (valid, true),
        Err(error) => {
            let Ok(valid) = std::str::from_utf8(&bytes[..error.valid_up_to()]) else {
                return XmlPrefix::NotXml;
            };
            // Allow a valid multi-byte UTF-8 sequence cut off by the 8 KiB read limit;
            // invalid UTF-8 later in the body still allows completed prolog/root tags
            // without accepting an unclosed truncated tag.
            (valid, error.error_len().is_none())
        }
    };
    let mut rest = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut saw_prolog = false;

    loop {
        rest = trim_xml_leading_whitespace(rest);
        if let Some(after_pi) = rest.strip_prefix("<?") {
            let is_xml_decl = after_pi.strip_prefix("xml").is_some_and(|tail| {
                tail.chars()
                    .next()
                    .is_none_or(|ch| is_xml_whitespace(ch) || ch == '?')
            });
            if is_xml_decl {
                saw_prolog = true;
            }
            let Some((pi_body, after_end)) = after_pi.split_once("?>") else {
                return if saw_prolog {
                    XmlPrefix::PrologOnly
                } else {
                    XmlPrefix::NotXml
                };
            };
            if !pi_body.chars().next().is_some_and(is_xml_name_start) {
                return if saw_prolog {
                    XmlPrefix::PrologOnly
                } else {
                    XmlPrefix::NotXml
                };
            }
            rest = after_end;
            continue;
        }
        if let Some(after_comment) = rest.strip_prefix("<!--") {
            let Some((_, after_end)) = after_comment.split_once("-->") else {
                return if saw_prolog {
                    XmlPrefix::PrologOnly
                } else {
                    XmlPrefix::NotXml
                };
            };
            rest = after_end;
            continue;
        }
        if let Some(after_bang) = rest.strip_prefix("<!") {
            let Some(after_kw) = after_bang
                .as_bytes()
                .get(..7)
                .filter(|kw| kw.eq_ignore_ascii_case(b"doctype"))
                .and_then(|_| after_bang.get(7..))
                .filter(|tail| tail.chars().next().is_some_and(is_xml_whitespace))
            else {
                return if saw_prolog {
                    XmlPrefix::PrologOnly
                } else {
                    XmlPrefix::NotXml
                };
            };
            saw_prolog = true;
            let Some(after_doctype) = skip_xml_doctype(after_kw) else {
                return XmlPrefix::PrologOnly;
            };
            rest = after_doctype;
            continue;
        }
        break;
    }

    let fallback = if saw_prolog {
        XmlPrefix::PrologOnly
    } else {
        XmlPrefix::NotXml
    };

    let Some(after_lt) = rest.strip_prefix('<') else {
        return fallback;
    };
    let Some((tag_name, mut tail)) = split_xml_name(after_lt) else {
        return fallback;
    };
    let (prefix, local_name) = match tag_name.split_once(':') {
        Some((p, local)) if !p.is_empty() && !local.is_empty() && !local.contains(':') => {
            (Some(p), local)
        }
        Some(_) => return fallback,
        None => (None, tag_name),
    };

    let mut found_ns: Option<Cow<'_, str>> = None;

    loop {
        let trimmed = trim_xml_leading_whitespace(tail);
        let saw_whitespace = trimmed.len() < tail.len();
        tail = trimmed;

        if tail.starts_with('>') || tail.starts_with("/>") {
            return XmlPrefix::Root(XmlRootElement {
                namespace_uri: found_ns.unwrap_or(Cow::Borrowed("")),
                local_name,
            });
        }
        if tail.is_empty() {
            return match found_ns {
                Some(namespace_uri) if allow_truncated_tag => XmlPrefix::Root(XmlRootElement {
                    namespace_uri,
                    local_name,
                }),
                _ => fallback,
            };
        }
        if !saw_whitespace {
            return fallback;
        }

        let Some((attr_name, after_attr)) = split_xml_name(tail) else {
            return fallback;
        };
        tail = trim_xml_leading_whitespace(after_attr);
        let Some(after_eq) = tail.strip_prefix('=') else {
            return fallback;
        };
        tail = trim_xml_leading_whitespace(after_eq);
        let (quote, after_quote) = if let Some(after) = tail.strip_prefix('"') {
            ('"', after)
        } else if let Some(after) = tail.strip_prefix('\'') {
            ('\'', after)
        } else {
            return fallback;
        };
        let Some((raw_value, after_val)) = after_quote.split_once(quote) else {
            return match found_ns {
                Some(namespace_uri) if allow_truncated_tag => XmlPrefix::Root(XmlRootElement {
                    namespace_uri,
                    local_name,
                }),
                _ => fallback,
            };
        };
        tail = after_val;

        let matches_target_ns = match prefix {
            None => attr_name == "xmlns",
            Some(expected) => attr_name.strip_prefix("xmlns:") == Some(expected),
        };
        if matches_target_ns && found_ns.is_none() {
            found_ns = Some(decode_xml_attr_value(raw_value));
        }
    }
}

fn split_xml_name(input: &str) -> Option<(&str, &str)> {
    let first = input.chars().next()?;
    if !is_xml_name_start(first) {
        return None;
    }
    let name_len: usize = input
        .chars()
        .take_while(|&ch| is_xml_name_char(ch))
        .map(char::len_utf8)
        .sum();
    Some(input.split_at(name_len))
}

fn skip_xml_doctype(after_doctype: &str) -> Option<&str> {
    let bytes = after_doctype.as_bytes();
    let mut idx = 0usize;
    let mut bracket_depth = 0usize;
    let mut quote: Option<u8> = None;

    while idx < bytes.len() {
        let byte = bytes[idx];
        if let Some(active_quote) = quote {
            if byte == active_quote {
                quote = None;
            }
            idx += 1;
            continue;
        }
        if bracket_depth > 0
            && let Some(after_comment) = bytes[idx..].strip_prefix(b"<!--")
        {
            let end = after_comment
                .windows(3)
                .position(|window| window == b"-->")?;
            idx += 4 + end + 3;
            continue;
        }
        match byte {
            b'"' | b'\'' => quote = Some(byte),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'>' if bracket_depth == 0 => return after_doctype.get(idx + 1..),
            _ => {}
        }
        idx += 1;
    }
    None
}

fn decode_xml_attr_value(raw: &str) -> Cow<'_, str> {
    if !raw.contains('&') {
        return Cow::Borrowed(raw);
    }
    Cow::Owned(
        raw.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}

fn is_xml_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n')
}

fn trim_xml_leading_whitespace(input: &str) -> &str {
    input.trim_start_matches(is_xml_whitespace)
}

fn is_xml_name_start(ch: char) -> bool {
    ch.is_alphabetic() || ch == '_'
}

fn is_xml_name_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':')
}

fn is_shadowed_by_linguist(db: &MimeDatabase, name: &OsStr, system_mime: &str) -> bool {
    let Some(candidate) = linguist::shadowing_candidate(name) else {
        return false;
    };
    let is_system_text = db.is_subclass(system_mime, "text/plain");
    let is_system_xml = db.is_subclass(system_mime, "application/xml");

    // Pattern 2a: Exact Linguist filename (e.g. `go.mod`) shadowed by a binary MIME suffix.
    if candidate.exact_filename {
        return !is_system_text;
    }

    // Pattern 2b: Single non-text MIME shadowed by a Linguist code language
    // (e.g. `.mts` -> `video/mp2t`, `.mdx` -> Sega ROM, `.res` -> Godot binary).
    if !is_system_text {
        // Do not treat MIMEs already marked as scripts (`text-x-script`) as binary shadows.
        return db.explicit_generic_icon(system_mime).as_deref() != Some("text-x-script");
    }

    // Pattern 2c: Single XML subclass MIME shadowed by a non-XML Linguist code language
    // (e.g. `.tsx` -> Tiled XML, `.sml` -> SMIL XML). Genuine XML code formats
    // (`.xhtml`, `.xslt`, `application/xml`) stay on the zero-I/O fast path.
    is_system_xml
        && !candidate.xml_based
        && !matches!(
            system_mime,
            "application/xml" | "text/xml" | "application/xhtml+xml" | "application/xslt+xml"
        )
}

fn candidate_matches_structure(
    db: &MimeDatabase,
    candidate: &str,
    is_text: bool,
    is_xml: bool,
) -> bool {
    let expects_text = db.is_subclass(candidate, "text/plain");
    if expects_text != is_text {
        return false;
    }
    if is_text && db.is_subclass(candidate, "application/xml") && !is_xml {
        return false;
    }
    true
}

#[cfg(test)]
mod tests;
