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

/// Decode the chosen MIME body and prepare its document for the isolated viewer.
/// Remote image permission applies to explicit HTTP(S) image elements only.
///
/// # Errors
/// Returns an error for malformed MIME or a message with no displayable body.
pub fn document(bytes: &[u8], remote_images: bool) -> Result<String> {
    prepare(bytes, remote_images, None).map(|(html, _)| html)
}

/// Give anchors opaque indices. The WebView delegate intercepts each navigation
/// before loading it, and the host dispatches the corresponding destination.
pub(super) fn reader_document(bytes: &[u8], remote: bool) -> Result<(String, Vec<String>)> {
    prepare(
        bytes,
        remote,
        Some(&Url::parse(crate::shared::view_protocol::LINK_BASE)?),
    )
}

fn prepare(
    bytes: &[u8],
    remote_images: bool,
    link_base: Option<&Url>,
) -> Result<(String, Vec<String>)> {
    let mut parsed = mime::parse(bytes)?;
    let mail = &parsed.root;
    if let Some((selected, html)) = decoded_body(mail, "text/html", &mut parsed.issues) {
        let images = Images::new(selected.related, remote_images);
        let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(html);
        return Ok(markup::render(&dom.document, &images, link_base));
    }
    let text = decoded_body(mail, "text/plain", &mut parsed.issues)
        .map(|(_, s)| s)
        .context("EML has no displayable text/html or text/plain MIME body")?;
    Ok((markup::plain(&text), Vec::new()))
}

/// List the distinct, absolute links in message order for explicit host actions.
///
/// # Errors
/// Returns an error when the MIME body cannot be decoded.
pub fn links(bytes: &[u8]) -> Result<Vec<String>> {
    let mut parsed = mime::parse(bytes)?;
    let mail = &parsed.root;
    let Some((_, html)) = decoded_body(mail, "text/html", &mut parsed.issues) else {
        return Ok(Vec::new());
    };
    let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(html);
    Ok(markup::links(&dom.document))
}
