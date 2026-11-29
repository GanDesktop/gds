use super::{
    html::{self, Document, Node},
    message::Message,
};

#[test]
fn invoice_preserves_totals_and_selects_the_real_plain_alternative() {
    let m = Message::parse(include_bytes!("assets/invoice.eml")).unwrap();
    let html = m.html.unwrap().plain();
    assert!(html.contains("订单合计\t¥178.00"));
    assert!(!html.contains("订单摘要预览"));
    assert!(m.text.contains("2 × ¥68.00"));
}

#[test]
fn ticket_resolves_related_start_and_only_registers_its_embedded_png() {
    let m = Message::parse(include_bytes!("assets/ticket.eml")).unwrap();
    assert!(m.html.is_some());
    assert_eq!(m.images.len(), 1);
    assert!(m.images.contains_key("gate@mail.demo"));
    assert!(!m.has_plain_part);
}

#[test]
fn html_only_keeps_code_newlines_and_nested_quotes_in_text_mode() {
    let m = Message::parse(include_bytes!("assets/review.eml")).unwrap();
    assert!(m.text.contains("SELECT subject\nFROM messages"));
    assert!(m.text.contains("\n  AND archived = 0"));
    assert!(m.text.contains("\n> > 最初的样本"));
    assert!(!m.has_plain_part);
}

#[test]
fn display_tree_drops_active_content_and_keeps_labels_for_disallowed_links() {
    let d = Document::parse(
        r#"<div><script>discard()</script><iframe>discarded</iframe><p hidden>hidden</p><a href="file:///tmp/test">visible</a> <a href="https://example.org/">safe</a></div>"#,
    );
    assert_eq!(d.plain(), "visible safe <https://example.org/>");
}

#[test]
fn grid_skips_cells_occupied_by_previous_rowspans() {
    let d = Document::parse(
        "<table><tr><th rowspan=2>A</th><td>B</td></tr><tr><td colspan=2>C</td></tr></table>",
    );
    fn cells(nodes: &[Node]) -> Option<&[html::Cell]> {
        nodes.iter().find_map(|n| match n {
            Node::Table { cells, .. } => Some(cells.as_slice()),
            Node::Group(_, _, ns) => cells(ns),
            _ => None,
        })
    }
    let last = cells(&d.0).unwrap().last().unwrap();
    assert_eq!((last.x, last.y, last.width), (1, 1, 2));
}

#[tokio::test]
#[ignore = "requires packaged Servo (set GDS_MAIL_SERVO)"]
async fn preview_clicks_only_visible_links_in_the_rendered_message() {
    let raw = br##"Content-Type: text/html; charset=utf-8

<body style="margin:0"><div style="width:100px;height:40px;position:relative">
<a href="https://example.org/report" style="display:block;width:80px;height:40px;background:#f00">Link</a>
<span style="position:absolute;top:0;left:30px;width:20px;height:40px;background:black"> </span></div>
<div style="height:700px">Plain text</div>
<a href="mailto:reader@example.org" style="display:block;width:40px;height:40px;background:#0f0">Mail</a>
<a hidden href="https://example.org/hidden">Hidden</a></body>"##;
    let frame = super::engine::preview(raw, false, 360).await.unwrap();
    let at = |x, y| {
        frame
            .regions
            .iter()
            .find(|r| r.x <= x && x < r.x + r.width && r.y <= y && y < r.y + r.height)
            .map(|r| frame.targets[r.target].as_str())
    };
    assert_eq!(at(10, 20), Some("https://example.org/report"));
    assert_eq!(at(40, 20), None); // Covered by an unrelated element.
    assert_eq!(at(100, 100), None); // Plain text and whitespace.
    assert_eq!(at(20, 760), Some("mailto:reader@example.org"));
    let png = image::load_from_memory(&frame.png).unwrap().to_rgb8();
    assert_eq!(png.dimensions(), (360, frame.height));
    assert_eq!(png.get_pixel(10, 35).0, [255, 0, 0]);
    assert_eq!(png.get_pixel(40, 35).0, [0, 0, 0]);
    assert_eq!(png.get_pixel(20, 775).0, [0, 255, 0]);
}
