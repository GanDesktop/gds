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

use super::super::message_files::Export;
use crate::entities::message::{decoded_body, mime};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use resources::Images;

#[derive(Default)]
pub(super) struct Prepared {
    pub html: String,
    pub links: Vec<String>,
    pub pictures: Vec<Picture>,
}

pub(super) struct Picture {
    src: String,
    label: String,
}

impl Picture {
    // src was decoded, dimension-checked and authorized by Images::img_src.
    pub(super) fn export(&self) -> Option<Export> {
        let (_, data) = self.src.split_once(',')?;
        Some(Export {
            name: self.label.clone(),
            bytes: STANDARD.decode(data).ok()?.into(),
        })
    }
}

/// Decode the chosen MIME body and prepare its document for the isolated viewer.
/// Remote image permission applies to explicit HTTP(S) image elements only.
///
/// # Errors
/// Returns an error for malformed MIME or a message with no displayable body.
pub fn document(bytes: &[u8], remote_images: bool) -> Result<String> {
    prepare(bytes, remote_images, None).map(|doc| doc.html)
}

/// Give anchors opaque indices. The WebView delegate intercepts each navigation
/// before loading it, and the host dispatches the corresponding destination.
pub(super) fn reader_document(bytes: &[u8], remote: bool) -> Result<Prepared> {
    prepare(
        bytes,
        remote,
        Some(&Url::parse(crate::shared::view_protocol::LINK_BASE)?),
    )
}

fn prepare(bytes: &[u8], remote_images: bool, link_base: Option<&Url>) -> Result<Prepared> {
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
    Ok(Prepared {
        html: markup::plain(&text),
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
