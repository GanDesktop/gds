use super::*;

#[test]
fn rich_paste_preserves_text_emphasis_list_and_link_in_both_versions() {
    let edit = paste::html(
        "<div>中文 <strong>A</strong> <a href='https://example.test/r?a=1&amp;b=2'><em>访</em>问</a></div><ol><li>一</li><li>二</li></ol><ul><li>三</li></ul>",
    ).unwrap();
    assert_eq!(edit.body, "中文 A 访问\n一\n二\n三");
    let (plain, html) = edit.format.alternatives(&edit.body);
    assert_eq!(
        plain,
        "中文 A 访问 <https://example.test/r?a=1&b=2>\n1. 一\n2. 二\n• 三"
    );
    assert!(html.contains("<strong>A</strong>"));
    assert!(html.contains("<a href=\"https://example.test/r?a=1&amp;b=2\"><em>访</em>问</a>"));
    assert!(html.contains(r#"value="2" style="list-style:none"><span aria-hidden="true">2. </span>二</li></ol><ul><li>三</li></ul>"#));
}

#[test]
fn rich_paste_excludes_remote_content_unsafe_links_and_pasted_cids() {
    let edit = paste::html(r#"<script>hide</script><style>url(bad)</style><iframe>secret</iframe><div style="background:url(track)" onclick="hide()"><a href="file:///tmp/private">keep</a> <a href="javascript:bad()">visible</a></div><img src="cid:forged" alt="picture"><img src="https://example.test/tracker">"#).unwrap();
    let (plain, html) = edit.format.alternatives(&edit.body);
    assert_eq!(plain, "keep visible\npicture");
    for forbidden in [
        "script",
        "file:",
        "javascript:",
        "cid:",
        "track",
        "<img",
        "onclick",
        "<iframe",
        "secret",
        "hide",
    ] {
        assert!(!html.contains(forbidden), "{forbidden} in {html}");
    }
    assert!(paste::html(&"a".repeat(paste::MAX_BYTES + 1)).is_err());
}

#[test]
fn rich_ranges_follow_unicode_edits_and_drop_broken_image_tokens() {
    let id = Uuid::new_v4();
    let mut f = Format::default();
    let old = "甲abc[图]";
    f.apply(3..6, Style::Bold);
    f.apply(6..old.len(), Style::Image(id));
    let new = "字甲abc[图]";
    f.changed(old, new);
    assert!(f.alternatives(new).1.contains("<strong>abc</strong>"));
    assert_eq!(f.alternatives(new).1.matches(&cid(id)).count(), 1);
    for r in &f.0 {
        assert!(new.get(r.range.clone()).is_some());
    }
    let finish = "字甲abc[新]";
    f.changed(new, finish);
    assert!(!f.uses(id));
    assert!(!f.alternatives(finish).1.contains("cid:"));
}

#[test]
fn rich_clipboard_converts_only_supported_inline_emphasis() {
    let fragment = paste::html(r#"<span style="font-weight:700; background-image:url(https://example.test/remote); font-style:italic">Office</span>"#).unwrap();
    let (plain, html) = fragment.format.alternatives(&fragment.body);
    assert_eq!(plain, "Office");
    assert!(html.contains("<strong><em>Office</em></strong>"));
    assert!(!html.contains("remote"));
}
