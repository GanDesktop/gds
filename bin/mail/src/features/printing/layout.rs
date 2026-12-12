//! Only locally resolved raster bytes enter img.src. The page CSS and markup belong to the client.
use super::Labels;
use crate::{
    entities::message::{Align, Group, Message, Node, raster},
    shared::markup::escape,
};
use anyhow::Result;
use mailparse::MailHeaderMap;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::{collections::HashMap, fs, path::Path};

pub(super) fn document(title: &str, lang: &str) -> String {
    let mut out = String::from("<!doctype html><html lang=\"");
    escape(&mut out, lang);
    out.push_str("\"><meta charset=utf-8><title>");
    escape(&mut out, title);
    out.push_str("</title><style>");
    out.push_str(zgui::include_css!("print.css"));
    out.push_str("</style><body>");
    out
}
pub(super) fn letter(out: &mut String, m: &Message, labels: &Labels, assets: &Path) -> Result<()> {
    out.push_str("<article><header><h1>");
    escape(
        out,
        if m.subject.trim().is_empty() {
            &labels.untitled
        } else {
            &m.subject
        },
    );
    out.push_str("</h1><dl>");
    if let Ok((fields, _)) = mailparse::parse_headers(m.headers()) {
        for (label, key) in [
            (&labels.from, "From"),
            (&labels.to, "To"),
            (&labels.cc, "Cc"),
            (&labels.bcc, "Bcc"),
            (&labels.reply_to, "Reply-To"),
            (&labels.date, "Date"),
        ] {
            for value in fields.get_all_values(key) {
                out.push_str("<div><dt>");
                escape(out, label);
                out.push_str("</dt><dd>");
                escape(out, &value);
                out.push_str("</dd></div>");
            }
        }
    }
    out.push_str("</dl></header>");
    if let Some(doc) = &m.html {
        // The filename comes entirely from the validated bytes. Repeated CID references
        // share one private file, including across copies in a printed conversation.
        let mut images = HashMap::new();
        for (cid, img) in &m.images {
            if let Some(bytes) = zgui_image::bytes_for_url(&img.url())
                && let Some(info) = raster::inspect(&bytes)
            {
                let name = format!(
                    "{:x}.{}",
                    Sha256::digest(&*bytes),
                    info.mime.trim_start_matches("image/")
                );
                let path = assets.join(&name);
                if !path.is_file() {
                    fs::write(path, &*bytes)?;
                }
                images.insert(cid.clone(), name);
            }
        }
        nodes(out, &doc.0, &images);
    } else {
        out.push_str("<div class=plain>");
        escape(out, &m.text);
        out.push_str("</div>");
    }
    let mut files = m.attachments.iter().filter(|a| !a.inline).peekable();
    if files.peek().is_some() {
        out.push_str("<aside><h2>");
        escape(out, &labels.attachments);
        out.push_str("</h2><ul>");
        for file in files {
            out.push_str("<li>");
            escape(
                out,
                if file.name.trim().is_empty() {
                    &file.mime
                } else {
                    &file.name
                },
            );
            out.push_str("</li>");
        }
        out.push_str("</ul></aside>");
    }
    out.push_str("</article>");
    Ok(())
}

fn nodes(out: &mut String, children: &[Node], images: &HashMap<String, String>) {
    for node in children {
        match node {
            Node::Text(t) => escape(out, t),
            Node::Break => out.push_str("<br>"),
            Node::Group(group, style, items) => {
                let tag = match group {
                    Group::Block => "div",
                    Group::Paragraph => "p",
                    Group::Heading => "h2",
                    Group::Quote => "blockquote",
                    Group::Pre => "pre",
                    Group::ListItem => "div",
                    Group::Inline => "span",
                };
                let align = match style.align {
                    Align::Left => "left",
                    Align::Right => "right",
                    Align::Center => "center",
                };
                let bullet = matches!(group, Group::ListItem);
                let _ = write!(
                    out,
                    "<{tag} class=\"{align}{}{}\">",
                    if style.bold { " bold" } else { "" },
                    if bullet { " bullet" } else { "" }
                );
                nodes(out, items, images);
                let _ = write!(out, "</{tag}>");
            }
            Node::Link(url, items) => {
                out.push_str("<span class=link>");
                nodes(out, items, images);
                out.push_str("</span>");
                if matches!(url.scheme(), "https" | "http" | "mailto") {
                    out.push_str(" <small>(");
                    escape(out, url.as_str());
                    out.push_str(")</small>");
                }
            }
            Node::Image { source, alt } => {
                let image = source
                    .split_once(':')
                    .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("cid"))
                    .and_then(|(_, cid)| {
                        percent_encoding::percent_decode_str(cid).decode_utf8().ok()
                    })
                    .and_then(|cid| images.get(cid.trim_matches(['<', '>'])));
                if let Some(filename) = image {
                    let _ = write!(out, "<img src=\"{filename}\" alt=\"");
                    escape(out, alt);
                    out.push_str("\">");
                } else {
                    escape(out, alt);
                }
            }
            Node::Table { cells, .. } => {
                out.push_str("<table>");
                let mut previous = None;
                for cell in cells {
                    if previous != Some(cell.y) {
                        if previous.is_some() {
                            out.push_str("</tr>");
                        }
                        out.push_str("<tr>");
                        previous = Some(cell.y);
                    }
                    let tag = if cell.header { "th" } else { "td" };
                    let _ = write!(
                        out,
                        "<{tag} rowspan=\"{}\" colspan=\"{}\">",
                        cell.height, cell.width
                    );
                    nodes(out, &cell.nodes, images);
                    let _ = write!(out, "</{tag}>");
                }
                if previous.is_some() {
                    out.push_str("</tr>");
                }
                out.push_str("</table>");
            }
        }
    }
}
