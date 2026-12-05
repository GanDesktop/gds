use crate::entities::message::{self as html, Document, Message, Node};

#[test]
fn mailbox_row_preserves_quoted_sender_and_only_dates_known_messages() {
    let mail = Message::parse(b"From: \"Smith, Jane\" <jane@example.net>\r\nDate: Thu, 1 Jan 1970 00:00:00 +0000\r\n\r\nHello").unwrap();
    assert_eq!(mail.sender_label, "Smith, Jane");
    assert_eq!(mail.sender_address.as_deref(), Some("jane@example.net"));
    assert_eq!(mail.sent_at, Some(std::time::UNIX_EPOCH));
    let no_date = Message::parse(b"From: jane@example.net\r\n\r\nHello").unwrap();
    assert_eq!(no_date.sender_label, "jane@example.net");
    assert_eq!((no_date.sender_address, no_date.sent_at), (None, None));
}

#[test]
fn invoice_preserves_totals_and_selects_the_real_plain_alternative() {
    let m = Message::parse(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/mail-reader/assets/invoice.eml"
    )))
    .unwrap();
    let html = m.html.unwrap().plain();
    assert!(html.contains("订单合计\t¥178.00"));
    assert!(!html.contains("订单摘要预览"));
    assert!(m.text.contains("2 × ¥68.00"));
}

#[test]
fn ticket_resolves_related_start_and_only_registers_its_embedded_png() {
    let m = Message::parse(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/mail-reader/assets/ticket.eml"
    )))
    .unwrap();
    assert!(m.html.is_some());
    assert_eq!(m.images.len(), 1);
    assert!(m.images.contains_key("gate@mail.demo"));
    assert!(!m.has_plain_part);
}

#[test]
fn html_only_keeps_code_newlines_and_nested_quotes_in_text_mode() {
    let m = Message::parse(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/mail-reader/assets/review.eml"
    )))
    .unwrap();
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

#[test]
fn reply_uses_the_declared_mailbox_and_falls_back_to_the_sender() {
    let redirected =
        Message::parse(b"From: sender@example.org\r\nReply-To: list@example.org\r\n\r\ntext")
            .unwrap();
    let direct = Message::parse(b"From: sender@example.org\r\n\r\ntext").unwrap();
    assert_eq!(redirected.reply_to, "list@example.org");
    assert_eq!(direct.reply_to, "sender@example.org");
}

#[test]
fn account_selection_before_and_after_headers_chooses_the_same_cli_operation() {
    use super::{Arguments, Operation};
    use clap::Parser;
    let id = uuid::Uuid::new_v4().to_string();
    for args in [
        ["gds-mail", "--account", &id, "headers"],
        ["gds-mail", "headers", "--account", &id],
    ] {
        let parsed = Arguments::try_parse_from(args).unwrap();
        assert_eq!(parsed.account.unwrap().to_string(), id);
        assert!(matches!(parsed.operation, Some(Operation::Headers { .. })));
        assert!(parsed.files.is_empty());
    }
}
