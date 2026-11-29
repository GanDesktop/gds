use super::{PAGE_BYTES, edge, printable};

#[test]
fn source_pages_preserve_utf8_and_show_undecodable_bytes() {
    let mut raw = vec![b'a'; PAGE_BYTES - 1];
    raw.extend_from_slice("📬".as_bytes());
    raw.extend_from_slice(b"\r\n\t\xff\0end");
    let boundary = edge(&raw, PAGE_BYTES);
    assert_eq!(boundary, PAGE_BYTES + 3);
    assert_eq!(
        printable(&raw[..boundary]) + &printable(&raw[boundary..]),
        printable(&raw)
    );
    assert!(printable(&raw).ends_with("📬\r\n\t\\xFF\\x00end"));
    assert_eq!(edge(b"\x80\x80text", 0), 0);
}
