use super::{Kind, Message};

#[test]
fn reads_the_html_alternative_in_document_order() {
    let raw = concat!(
        "From: example@example.test\r\nMIME-Version: 1.0\r\n",
        "Content-Type: multipart/alternative; boundary=parts\r\n\r\n",
        "--parts\r\nContent-Type: text/plain\r\n\r\nSummary only.\r\n",
        "--parts\r\nContent-Type: text/html; charset=utf-8\r\n\r\n",
        "<h2>Invoice</h2><p>Amount <b>128</b>.40 EUR</p>",
        "<blockquote><p>Due Friday</p><a href='https://example.test/pay'><b>Pay</b> here</a></blockquote>",
        "<table><tr><th>Item</th><td>Seats</td></tr></table>",
        "<p hidden>Tracking</p><img src='cid:logo' alt='Publisher logo'>\r\n--parts--\r\n",
    );
    let rows = Message::parse(raw.as_bytes()).expect("invoice").passages();
    let text: Vec<_> = rows.iter().map(|row| row.text.as_str()).collect();
    assert_eq!(
        text,
        [
            "Invoice",
            "Amount 128.40 EUR",
            "Due Friday",
            "Pay here",
            "Item",
            "Seats",
            "Publisher logo"
        ]
    );
    assert!(
        rows[0].kind == Kind::Heading
            && rows[4].kind == Kind::TableHeader
            && rows[6].kind == Kind::Image
    );
    assert!(rows[2].quoted && rows[3].quoted && !rows[4].quoted);
    assert_eq!(
        rows[3].link.as_ref().map(|url| url.as_str()),
        Some("https://example.test/pay")
    );
}

#[test]
fn plain_messages_keep_content_and_quote_order() {
    let mail = Message::parse(b"Subject: note\r\nContent-Type: text/plain\r\n\r\nFirst line\r\n\r\n> Quoted line\r\nLast line").expect("plain message");
    let rows = mail.passages();
    assert_eq!(
        rows.iter()
            .map(|p| (p.text.as_str(), p.quoted))
            .collect::<Vec<_>>(),
        [
            ("First line", false),
            ("> Quoted line", true),
            ("Last line", false)
        ]
    );
}
