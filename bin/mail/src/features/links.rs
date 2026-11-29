//! Describe concrete discrepancies in a displayed link before handing it to the browser.
use crate::entities::message::{Document, Node};
use url::Url;

pub(crate) enum Notice {
    DifferentHost(String),
    UserInfo,
    InternationalDomain,
}

fn caption(nodes: &[Node], value: &mut String) {
    for node in nodes {
        match node {
            Node::Text(label) => value.push_str(label),
            Node::Image { alt, .. } => value.push_str(alt),
            Node::Group(_, _, children) | Node::Link(_, children) => caption(children, value),
            Node::Break => value.push(' '),
            Node::Table { cells, .. } => {
                for cell in cells {
                    caption(&cell.nodes, value);
                    value.push(' ');
                }
            }
        }
    }
}

fn named_host(label: &str) -> Option<String> {
    let label = label.trim();
    if label.is_empty() || label.chars().any(char::is_whitespace) {
        return None;
    }
    let url = if label.contains("://") {
        Url::parse(label).ok()?
    } else {
        let authority = label.split(['/', '?', '#']).next()?;
        if !authority.contains('.') || authority.contains('@') {
            return None;
        }
        Url::parse(&format!("https://{label}")).ok()?
    };
    matches!(url.scheme(), "http" | "https")
        .then(|| url.host_str().map(str::to_owned))
        .flatten()
}

fn claimed_host(nodes: &[Node], dest: &Url, host: &str) -> Option<String> {
    nodes.iter().find_map(|node| match node {
        Node::Link(href, nodes) if href == dest => {
            let mut label = String::new();
            caption(nodes, &mut label);
            named_host(&label)
                .filter(|name| name.trim_end_matches('.') != host.trim_end_matches('.'))
        }
        Node::Group(_, _, children) => claimed_host(children, dest, host),
        Node::Table { cells, .. } => cells
            .iter()
            .find_map(|c| claimed_host(&c.nodes, dest, host)),
        _ => None,
    })
}

pub(crate) fn inspect(url: &Url, document: Option<&Document>) -> Option<Notice> {
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    if let Some(shown) = document.and_then(|body| claimed_host(&body.0, url, host)) {
        return Some(Notice::DifferentHost(shown));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Some(Notice::UserInfo);
    }
    host.split('.')
        .any(|part| part.starts_with("xn--"))
        .then_some(Notice::InternationalDomain)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reviews_visible_addresses_userinfo_and_internationalized_hosts() -> anyhow::Result<()> {
        let address = Url::parse("https://billing.example/receipt")?;
        let mail = Document::parse(
            r#"<table><tr><td><a href="https://billing.example/receipt"><b>accounts.</b>example</a></td></tr></table>"#,
        );
        assert!(
            matches!(inspect(&address,Some(&mail)),Some(Notice::DifferentHost(name)) if name=="accounts.example")
        );
        let ordinary = Document::parse(
            r#"<a href="https://billing.example/receipt">View receipt</a><a href="https://billing.example/receipt">https://BILLING.example/receipt</a>"#,
        );
        assert!(inspect(&address, Some(&ordinary)).is_none());
        assert!(matches!(
            inspect(
                &Url::parse("https://accounts.example@billing.example/")?,
                None
            ),
            Some(Notice::UserInfo)
        ));
        assert!(matches!(
            inspect(&Url::parse("https://例子.example/")?, None),
            Some(Notice::InternationalDomain)
        ));
        assert!(inspect(&Url::parse("mailto:reader@localhost")?, None).is_none());
        Ok(())
    }
}
