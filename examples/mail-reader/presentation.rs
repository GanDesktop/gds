//! Build a standalone, inert document for the browser-backed message view.

mod css;
mod markup;
mod resources;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::RcDom;
use url::{Host, Url};

use crate::message::body;
use resources::Images;

/// Decode the chosen MIME body and prepare its document for the isolated viewer.
/// Remote image permission applies to explicit HTTP(S) image elements only.
///
/// # Errors
/// Returns an error for malformed MIME or a message with no displayable body.
pub fn document(bytes: &[u8], remote_images: bool) -> Result<String> {
    prepare(bytes, remote_images, None).map(|(html, _)| html)
}

/// Wrap the sanitized message in the trusted layout probe. Only the outer page
/// can run script. The frame contains opaque link indices, never destinations.
pub(super) fn preview_document(bytes: &[u8], remote: bool) -> Result<(String, Vec<String>)> {
    let base = Url::parse("about:blank#")?;
    let (message, targets) = prepare(bytes, remote, Some(&base))?;
    let mut page = String::from(include_str!("presentation/preview.html").trim_end());
    markup::escape(&mut page, &message);
    page.push_str(r#""></iframe>"#);
    Ok((page, targets))
}

/// Prepare a view with links routed to the host's loopback activation endpoint.
/// The host supplies its own unguessable path, e.g. `http://127.0.0.1:PORT/TOKEN/`.
/// The ordered destinations correspond to the zero-based index in each generated URL.
///
/// # Errors
/// Returns an error for an invalid callback base or an unreadable MIME body.
pub fn interactive_document(
    bytes: &[u8],
    remote_images: bool,
    link_base: &Url,
) -> Result<(String, Vec<String>)> {
    let is_loopback = match link_base.host() {
        Some(Host::Ipv4(host)) => host.is_loopback(),
        Some(Host::Ipv6(host)) => host.is_loopback(),
        Some(Host::Domain(host)) => host == "localhost",
        None => false,
    };
    ensure!(
        matches!(link_base.scheme(), "http" | "https")
            && is_loopback
            && link_base.username().is_empty()
            && link_base.password().is_none()
            && link_base.query().is_none()
            && link_base.fragment().is_none()
            && link_base.path().len() > 1
            && link_base.path().ends_with('/'),
        "Link confirmation requires a loopback URL with a capability path ending in /"
    );
    prepare(bytes, remote_images, Some(link_base))
}

fn prepare(
    bytes: &[u8],
    remote_images: bool,
    link_base: Option<&Url>,
) -> Result<(String, Vec<String>)> {
    let mail = mailparse::parse_mail(bytes)?;
    if let Some(selected) = body(&mail, "text/html", None) {
        let images = Images::new(selected.related, remote_images);
        let dom = html5ever::parse_document(RcDom::default(), Default::default())
            .one(selected.part.get_body()?);
        return Ok(markup::render(&dom.document, &images, link_base));
    }
    let text = body(&mail, "text/plain", None)
        .context("EML has no displayable text/html or text/plain MIME body")?
        .part
        .get_body()?;
    Ok((markup::plain(&text), Vec::new()))
}

/// List the distinct, absolute links in message order for explicit host actions.
///
/// # Errors
/// Returns an error when the MIME body cannot be decoded.
pub fn links(bytes: &[u8]) -> Result<Vec<String>> {
    let mail = mailparse::parse_mail(bytes)?;
    let Some(selected) = body(&mail, "text/html", None) else {
        return Ok(Vec::new());
    };
    let dom = html5ever::parse_document(RcDom::default(), Default::default())
        .one(selected.part.get_body()?);
    Ok(markup::links(&dom.document))
}
