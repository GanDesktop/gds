//! Build a standalone, inert document for the browser-backed message view.

mod css;
mod markup;
mod resources;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result};
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::RcDom;
use url::Url;

use crate::entities::message::{decoded_body, mime};
use resources::Images;

/// How a message opts into host dark mode.
///
/// Only plain/unstyled messages and HTML whose author explicitly declared dark-mode support
/// enter dark mode; styled legacy HTML without opt-in always stays on light paper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ThemeSupport {
    /// `text/plain` or unstyled semantic HTML with no author colors/backgrounds.
    PlainOrUnstyled,
    /// Author declared explicit dark CSS (`@media (prefers-color-scheme: dark)` or `light-dark()`).
    ExplicitDarkCss,
    /// Author declared `color-scheme` containing `dark` alongside color styles without dark CSS rules.
    DeclaredColorScheme,
    /// Styled HTML without dark-mode opt-in: always renders on light paper.
    #[default]
    LightOnly,
}

#[derive(Default)]
pub(super) struct Prepared {
    pub html: String,
    pub links: Vec<String>,
    pub remote_images: Vec<String>,
    pub theme_support: ThemeSupport,
}

/// Decode the chosen MIME body and prepare its document for the standalone HTML export.
///
/// # Errors
/// Returns an error for malformed MIME or a message with no displayable body.
pub fn document(bytes: &[u8]) -> Result<String> {
    prepare(bytes, None, false).map(|doc| doc.html)
}

/// The reader accepts embedded images and gives anchors opaque indices for host actions.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn reader_document(bytes: &[u8]) -> Result<Prepared> {
    reader_document_with_remote(bytes, false)
}

/// Prepare a reader document, optionally preserving opaque-indexed remote image references.
pub(super) fn reader_document_with_remote(bytes: &[u8], remote_images: bool) -> Result<Prepared> {
    prepare(bytes, Some(&Url::parse(super::LINK_BASE)?), remote_images)
}

fn prepare(bytes: &[u8], link_base: Option<&Url>, remote_images: bool) -> Result<Prepared> {
    let mut parsed = mime::parse(bytes)?;
    let mail = &parsed.root;
    if let Some((selected, html)) = decoded_body(mail, "text/html", &mut parsed.issues) {
        let images = Images::new(selected.related, remote_images);
        let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(html);
        return Ok(markup::render(&dom.document, images, link_base));
    }
    let text = decoded_body(mail, "text/plain", &mut parsed.issues)
        .map(|(_, s)| s)
        .context("EML has no displayable text/html or text/plain MIME body")?;
    Ok(Prepared {
        html: markup::plain(&text),
        theme_support: ThemeSupport::PlainOrUnstyled,
        ..Default::default()
    })
}

/// List the distinct, absolute links in message order for explicit host actions.
///
/// # Errors
/// Returns an error when the MIME body cannot be decoded.
pub fn links(bytes: &[u8]) -> Result<Vec<String>> {
    document_items(bytes, markup::links)
}

pub fn external_origins(bytes: &[u8]) -> Result<Vec<String>> {
    document_items(bytes, markup::hosts)
}

fn document_items(
    bytes: &[u8],
    collect: fn(&markup5ever_rcdom::Handle) -> Vec<String>,
) -> Result<Vec<String>> {
    let mut parsed = mime::parse(bytes)?;
    let mail = &parsed.root;
    let Some((_, html)) = decoded_body(mail, "text/html", &mut parsed.issues) else {
        return Ok(Vec::new());
    };
    let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(html);
    Ok(collect(&dom.document))
}
