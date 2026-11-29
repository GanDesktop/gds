//! Validate an HTTP collection root before using its separate credentials.
use anyhow::{Result, ensure};
use url::{Host, Url};

pub(crate) fn collection_url(value: &str) -> Result<String> {
    let mut url = Url::parse(value.trim())?;
    let local = matches!(url.host(),Some(Host::Ipv4(ip)) if ip.is_loopback())
        || matches!(url.host(),Some(Host::Ipv6(ip)) if ip.is_loopback());
    ensure!(
        url.host().is_some() && (url.scheme() == "https" || url.scheme() == "http" && local),
        "Use HTTPS or a loopback test server"
    );
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Enter credentials separately from the collection URL"
    );
    if !url.path().ends_with('/') {
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Invalid collection URL"))?
            .push("");
    }
    Ok(url.into())
}
