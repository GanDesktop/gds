use super::*;

#[test]
fn comments_folding_and_commas_preserve_the_order_of_list_commands() {
    let (headers, _) = mailparse::parse_headers(b"List-Id: Weekly <news.example>\r\nList-Subscribe: <mailto:join@example.org>\r\nList-Unsubscribe: (Old (example <https://ignore.test/>)) <https://ex.test/u?a=b,c>,\r\n <mailto:off@example.org?subject=unsubscribe>, bad,<https://ignore.test/>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\nDKIM-Signature: placeholder\r\n\r\n").unwrap();
    let list = List::read(&headers).unwrap();
    assert_eq!(list.id.as_deref(), Some("news.example"));
    assert_eq!(list.subscribe[0].path(), "join@example.org");
    assert_eq!(list.unsubscribe.len(), 2);
    assert_eq!(list.one_click_candidate().unwrap().query(), Some("a=b,c"));
}

#[test]
fn ambiguous_or_ineligible_fields_do_not_offer_one_click() {
    for extra in [
        "List-Unsubscribe: <https://else.test/>",
        "List-Unsubscribe-Post: List-Unsubscribe=One-Click",
    ] {
        let fields = format!(
            "List-Id: <weekly.example>\r\nDKIM-Signature: placeholder\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\nList-Unsubscribe: <https://good.test/path>\r\n{extra}\r\n\r\n"
        );
        let (headers, _) = mailparse::parse_headers(fields.as_bytes()).unwrap();
        assert!(
            List::read(&headers)
                .unwrap()
                .one_click_candidate()
                .is_none()
        );
    }
    for targets in [
        "<http://good.test/path>",
        "<https://one.test>, <https://two.test>",
        "<https://name@host.test>",
        "<file:///tmp/test>",
    ] {
        let fields = format!(
            "List-Id: <weekly.example>\r\nDKIM-Signature: placeholder\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\nList-Unsubscribe: {targets}\r\n\r\n"
        );
        let (headers, _) = mailparse::parse_headers(fields.as_bytes()).unwrap();
        assert!(
            List::read(&headers)
                .unwrap()
                .one_click_candidate()
                .is_none()
        );
    }
}
