use super::{Prepared, ThemeSupport, document, links, reader_document};
use crate::features::render::LINK_BASE;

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
    let html = document(bytes).unwrap();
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
fn ticket_keeps_inline_images_and_replaces_external_images_with_alt_text() {
    let mail = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/mail-reader/assets/ticket.eml"
    ));
    let offline = document(mail).unwrap();
    assert!(offline.contains("src=\"data:image/png;base64,iVBORw"));
    assert!(offline.contains("<span>主办方横幅</span>"));
    assert!(!offline.contains("assets.example.invalid"));
}

#[test]
fn blocked_image_alt_is_visible_escaped_text() {
    let mail = email(
        r#"<img src="https://images.example/banner" alt="Our &lt;offer&gt; &amp; news"><img src="https://images.example/pixel" alt="">"#,
    );
    let offline = document(&mail).unwrap();
    assert!(offline.contains("<span>Our &lt;offer&gt; &amp; news</span><img alt=\"\">"));
    assert!(!offline.contains("images.example"));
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
    let page = document(ticket.as_bytes()).unwrap();
    assert!(page.contains("background-image:url(\"data:image/png;base64,iVBORw"));
    let mislabeled = ticket.replace("Content-Type: image/png", "Content-Type: image/jpeg");
    let page = document(mislabeled.as_bytes()).unwrap();
    assert!(page.contains("票号 0719"));
    assert!(!page.contains("data:image/"));
}

#[test]
fn external_resources_and_active_content_are_removed() {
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
    let page = document(&bytes).unwrap();
    assert!(page.contains("color:navy;"));
    assert!(page.contains("border-radius:8px;"));
    assert!(page.contains("style=\"padding:4px;\""));
    assert!(!page.contains("images.example/approved"));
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
    let html = document(&bytes).unwrap();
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
    } = reader_document(&bytes).unwrap();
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
    assert!(!document(&bytes).unwrap().contains(" href="));
}

#[test]
fn plain_mail_has_no_routes() {
    let mail = b"Content-Type: text/plain\r\n\r\nplain";
    let Prepared {
        html,
        links: destinations,
        ..
    } = reader_document(mail).unwrap();
    assert!(destinations.is_empty());
    assert_eq!(html, document(mail).unwrap());
}

#[test]
fn plain_only_messages_are_escaped_and_preserve_newlines() {
    let mail = b"Content-Type: text/plain; charset=utf-8\r\n\r\nfirst <tag>\nsecond & last";
    let html = document(mail).unwrap();
    assert!(html.contains("first &lt;tag&gt;\nsecond &amp; last"));
    assert!(links(mail).unwrap().is_empty());
}

#[test]
fn named_font_fallback_preserves_css_priority_and_keywords() {
    let mail = email(
        r#"<style>p { font-family: "An offline font" !important } b { font: inherit }
        i { font-family: var(--mail-font) } small {font:menu} </style>
        <p style="font:24px/28px Menlo, Monaco, Lucida Console, Arial">482731</p>"#,
    );
    let page = document(&mail).unwrap().replace(' ', "");
    assert!(page.contains(r#""Anofflinefont",sans-serif!important;"#));
    assert!(page.contains("font:24px/28pxMenlo,Monaco,LucidaConsole,Arial,sans-serif;"));
    assert!(page.contains("font:inherit;"));
    assert!(page.contains("font-family:var(--mail-font);"));
    assert!(page.contains("font:menu;"));
}

#[test]
fn theme_support_classifies_opt_in_dark_and_styled_light_emails() {
    // Plain text and unstyled semantic HTML (including layout-only or currentColor rules) follow dark mode.
    assert_eq!(
        reader_document(b"Content-Type: text/plain\r\n\r\nhello")
            .unwrap()
            .theme_support,
        ThemeSupport::PlainOrUnstyled
    );
    for unstyled in [
        "<p>Simple reply with <a href='https://example.org'>a link</a></p>",
        "<body style='margin:0;padding:8px;font-family:sans-serif'><table style='border:0'><tr><td>Hi</td></tr></table></body>",
        "<blockquote style='border-left:2px solid;padding-left:8px;color:inherit;background:transparent'>Quoted</blockquote>",
        r#"<head><meta name="color-scheme" content="light dark"></head><body><p>Unstyled dark meta</p></body>"#,
    ] {
        assert_eq!(
            reader_document(&email(unstyled)).unwrap().theme_support,
            ThemeSupport::PlainOrUnstyled,
            "expected PlainOrUnstyled for: {unstyled}"
        );
    }

    // Explicit dark-mode CSS (`@media (prefers-color-scheme: dark)`, `<style media=...>`, `light-dark()`).
    for dark_css in [
        "<style>body{background:#fff;color:#111}@media (prefers-color-scheme: dark){body{background:#121820;color:#f0f4f8}}</style><p>hi</p>",
        r#"<style media="screen and (prefers-color-scheme: dark)">body{background:#111;color:#eee}</style><p>hi</p>"#,
        "<style>body{background:light-dark(#fff,#121820);color:light-dark(#111,#eee)}</style><p>hi</p>",
    ] {
        assert_eq!(
            reader_document(&email(dark_css)).unwrap().theme_support,
            ThemeSupport::ExplicitDarkCss,
            "expected ExplicitDarkCss for: {dark_css}"
        );
    }

    // Styled HTML with `<meta name="color-scheme" content="light dark">` or CSS `color-scheme: light dark`.
    for declared in [
        r#"<head><meta name="color-scheme" content="light dark"></head><body style="color:#222"><p>Hi</p></body>"#,
        r#"<style>:root{color-scheme: light dark} p{color:#333}</style><p>Hi</p>"#,
    ] {
        assert_eq!(
            reader_document(&email(declared)).unwrap().theme_support,
            ThemeSupport::DeclaredColorScheme,
            "expected DeclaredColorScheme for: {declared}"
        );
    }

    // Styled HTML without dark opt-in (including light-only media/meta, bgcolor, inline colors, colored borders) stays LightOnly.
    for light_only in [
        "<body bgcolor='#ffffff'><p>Legacy</p></body>",
        "<body style='margin:0'><div style='width:140px;margin:16px auto;background:#ffffff;color:#222222'>Card</div></body>",
        "<body style='margin:0'><div style='border:1px solid #dadce0'>Bordered card</div></body>",
        "<font color='#333333'>Font tag</font>",
        r#"<head><meta name="color-scheme" content="light"></head><body><p>Explicit light meta</p></body>"#,
        "<style>@media (prefers-color-scheme: light){body{background:#fff;color:#111}}</style><p>Light media only</p>",
    ] {
        assert_eq!(
            reader_document(&email(light_only)).unwrap().theme_support,
            ThemeSupport::LightOnly,
            "expected LightOnly for: {light_only}"
        );
    }
}
