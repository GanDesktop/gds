use super::{Prepared, document, links, reader_document};
use crate::shared::view_protocol::LINK_BASE;

fn email(html: &str) -> Vec<u8> {
    format!("Content-Type: text/html; charset=utf-8\r\nMIME-Version: 1.0\r\n\r\n{html}")
        .into_bytes()
}

#[test]
fn responsive_newsletter_keeps_its_cascade_and_real_table() {
    let bytes = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/mail-reader/presentation/newsletter.eml"
    ));
    let html = document(bytes, false).unwrap();
    assert!(html.starts_with("<!doctype html><html lang=\"zh-CN\"><head><meta charset="));
    assert!(html.contains("@media"));
    assert!(html.contains(".stations td:last-child"));
    assert!(html.contains("linear-gradient("));
    assert!(html.contains("clamp("));
    assert!(html.contains("<td><div class=\"track\"><div class=\"bar\" style=\"width:72%;\""));
    assert!(html.contains("112 次"));
    assert_eq!(
        links(bytes).unwrap(),
        vec!["https://riverside.example/reports/november"]
    );
    assert!(!html.contains("href="));
}

#[test]
fn inline_ticket_survives_offline_and_external_images_require_opt_in() {
    let mail = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/mail-reader/assets/ticket.eml"
    ));
    let offline = document(mail, false).unwrap();
    let online = document(mail, true).unwrap();
    assert!(offline.contains("src=\"data:image/png;base64,iVBORw"));
    assert!(offline.contains("<span>主办方横幅</span>"));
    assert!(!offline.contains("assets.example.invalid"));
    assert!(online.contains("src=\"https://assets.example.invalid/sponsor.png\""));
}

#[test]
fn blocked_image_alt_is_visible_escaped_text_only_until_loading_is_enabled() {
    let mail = email(
        r#"<img src="https://images.example/banner" alt="Our &lt;offer&gt; &amp; news"><img src="https://images.example/pixel" alt="">"#,
    );
    let offline = document(&mail, false).unwrap();
    assert!(offline.contains("<span>Our &lt;offer&gt; &amp; news</span><img alt=\"\">"));
    assert!(!offline.contains("images.example"));
    let online = document(&mail, true).unwrap();
    assert!(online.contains(
        "<img src=\"https://images.example/banner\" alt=\"Our &lt;offer&gt; &amp; news\">"
    ));
    assert!(!online.contains("<span>"));
}

#[test]
fn related_raster_backgrounds_resolve_even_with_an_attachment_filename() {
    let ticket = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/mail-reader/assets/ticket.eml"
    ))
    .replace(
        "Content-ID: <gate@mail.demo>",
        "Content-ID: <gate@mail.demo>\nContent-Disposition: attachment; filename=gate.png",
    )
    .replace(
        "<h2>",
        "<style>h2{background-image:url('cid:gate%40mail.demo')}</style><h2>",
    );
    let page = document(ticket.as_bytes(), false).unwrap();
    assert!(page.contains("background-image:url(\"data:image/png;base64,iVBORw"));
    let mislabeled = ticket.replace("Content-Type: image/png", "Content-Type: image/jpeg");
    let page = document(mislabeled.as_bytes(), false).unwrap();
    assert!(page.contains("票号 0719"));
    assert!(!page.contains("data:image/"));
}

#[test]
fn only_explicit_remote_img_sources_are_permitted() {
    let bytes = email(
        r#"<head><meta http-equiv="refresh" content="3;url=https://redirect.example/">
        <link rel="stylesheet" href="https://css.example/theme.css">
        <style>@import "https://css.example/base"; @font-face {font-family:one;src:url(https://font.example/f)}
        .note {color:navy; background:url(https://css.example/bg); border-radius:8px}
        </style></head><body><p class=note style="padding:4px;background:image-set('https://css.example/2x' 2x)">held</p>
        <script>active_example()</script><form><input value="form-example"></form>
        <iframe src="https://framed.example"></iframe><img src="file:///example.png">
        <img src="data:image/svg+xml;base64,PHN2Zy8+"><img src="https://images.example/approved.jpg"></body>"#,
    );
    let page = document(&bytes, true).unwrap();
    assert!(page.contains("color:navy;"));
    assert!(page.contains("border-radius:8px;"));
    assert!(page.contains("style=\"padding:4px;\""));
    assert!(page.contains("images.example/approved"));
    assert!(!page.contains("css.example"));
    assert!(!page.contains("redirect.example"));
    assert!(!page.contains("font.example"));
    assert!(!page.contains("active_example"));
    assert!(!page.contains("form-example"));
    assert!(!page.contains("framed.example"));
    assert!(!page.contains("file:///"));
    assert!(!page.contains("image/svg+xml"));
}

#[test]
fn links_are_ordered_deduplicated_and_inert() {
    let bytes = email(
        r#"<a href="mailto:desk@example.org">Desk</a><a href="file:///draft">Local</a>
        <a href="https://reports.example/weekly">Report</a><a href="mailto:desk@example.org">Desk</a>"#,
    );
    let html = document(&bytes, false).unwrap();
    assert!(html.contains("<a>Local</a>"));
    assert!(!html.contains("href="));
    assert_eq!(
        links(&bytes).unwrap(),
        ["mailto:desk@example.org", "https://reports.example/weekly"]
    );
}

#[test]
fn interactive_anchors_use_stable_host_indices_and_export_stays_inert() {
    let bytes = email(
        r#"<a href="HTTPS://EXAMPLE.ORG:443/a">One</a>
        <a href="mailto:desk@example.org">Two</a><a href="https://example.org/a">Again</a>
        <a href="file:///x">Local file</a><a href="javascript:void(0)">Other</a>
        <a href="/path">Relative</a><span href="https://unlisted.example">Span</span>
        <form><a href="https://hidden.example">Discard</a></form>"#,
    );
    let Prepared {
        html,
        links: destinations,
        ..
    } = reader_document(&bytes, false).unwrap();
    assert_eq!(
        destinations,
        ["https://example.org/a", "mailto:desk@example.org"]
    );
    assert_eq!(destinations, links(&bytes).unwrap());
    assert_eq!(html.matches(" href=").count(), 3);
    assert_eq!(html.matches(&format!(r#"href="{LINK_BASE}0""#)).count(), 2);
    assert!(html.contains(&format!(r#"href="{LINK_BASE}1">Two</a>"#)));
    assert!(html.contains("<a>Local file</a><a>Other</a>"));
    assert!(html.contains("<a>Relative</a><span>Span</span>"));
    assert!(!document(&bytes, false).unwrap().contains(" href="));
}

#[test]
fn plain_mail_has_no_routes() {
    let mail = b"Content-Type: text/plain\r\n\r\nplain";
    let Prepared {
        html,
        links: destinations,
        ..
    } = reader_document(mail, false).unwrap();
    assert!(destinations.is_empty());
    assert_eq!(html, document(mail, false).unwrap());
}

#[test]
fn plain_only_messages_are_escaped_and_preserve_newlines() {
    let mail = b"Content-Type: text/plain; charset=utf-8\r\n\r\nfirst <tag>\nsecond & last";
    let html = document(mail, false).unwrap();
    assert!(html.contains("first &lt;tag&gt;\nsecond &amp; last"));
    assert!(links(mail).unwrap().is_empty());
}

#[test]
fn picture_indices_only_refer_to_authorized_inline_bytes() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let mail = include_bytes!("../../../../tests/reader-find.eml");
    let receipt = reader_document(mail, false).unwrap();
    assert_eq!(receipt.pictures.len(), 1);
    let embedded = receipt.pictures[0].export().unwrap();
    assert_eq!(embedded.name, "Library stamp");
    let data = STANDARD.encode(&embedded.bytes);
    let bytes = email(&format!(
        r#"<img src="https://example.org/remote.png" data-gds-picture="99">
        <img alt="Local &amp; decoded" src="data:image/png;base64,{data}" data-gds-picture="98">
        <img src="data:image/png;base64,bm90IHBpeGVscw==">"#
    ));
    for remote in [false, true] {
        let prepared = reader_document(&bytes, remote).unwrap();
        assert_eq!(prepared.html.matches(" data-gds-picture=").count(), 1);
        assert!(prepared.html.contains(r#"data-gds-picture="0""#));
        let image = prepared.pictures[0].export().unwrap();
        assert_eq!(image.name, "Local & decoded");
        assert_eq!(image.bytes, embedded.bytes);
    }
    assert!(
        !document(&bytes, false)
            .unwrap()
            .contains("data-gds-picture")
    );
}
