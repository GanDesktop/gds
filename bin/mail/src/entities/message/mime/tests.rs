use super::*;
use crate::entities::message::decoded_body;

#[test]
fn chinese_and_missing_charsets_preserve_meaning_or_report_loss() {
    use encoding_rs::{BIG5, GB18030};
    for (encoding, text_value, label) in [
        (GB18030, "项目收据𠀀", "GB18030"),
        (BIG5, "服務費用", "Big5"),
    ] {
        let (payload, _, errors) = encoding.encode(text_value);
        assert!(!errors);
        let mut raw = format!("Content-Type: text/plain; charset={label}\r\n\r\n").into_bytes();
        raw.extend_from_slice(&payload);
        let mut mail = parse(&raw).expect("mail");
        assert_eq!(
            text(&mail.root, &mut mail.issues).as_deref(),
            Some(text_value)
        );
        assert!(mail.issues.is_empty());
    }
    for (bytes, expected_warning) in [("未声明的 UTF-8".as_bytes(), false), (&b"\xff"[..], true)]
    {
        let mut raw = b"Subject: unicode\n\n".to_vec();
        raw.extend_from_slice(bytes);
        let mut mail = parse(&raw).expect("mail");
        let value = text(&mail.root, &mut mail.issues).expect("visible fallback");
        assert_eq!(value, String::from_utf8_lossy(bytes));
        assert_eq!(mail.issues.contains(&Issue::Charset), expected_warning);
    }
}

#[test]
fn deep_or_many_parts_do_not_hide_the_readable_sibling() {
    let prefix = b"Content-Type: multipart/mixed; boundary=outer\r\n\r\n--outer\r\n\r\nreadable\r\n--outer\r\n";
    let mut raw = prefix.to_vec();
    for n in 0..MAX_DEPTH + 2 {
        raw.extend_from_slice(
            format!("Content-Type: multipart/mixed; boundary=b{n}\r\n\r\n--b{n}\r\n").as_bytes(),
        );
    }
    raw.extend_from_slice(b"\r\nleaf\r\n");
    for n in (0..MAX_DEPTH + 2).rev() {
        raw.extend_from_slice(format!("--b{n}--\r\n").as_bytes());
    }
    raw.extend_from_slice(b"--outer--\r\n");
    let mail = parse(&raw).expect("bounded mail");
    assert!(mail.issues.contains(&Issue::StructureLimit));
    assert_eq!(
        decoded_body(&mail.root, "text/plain", &mut Vec::new())
            .expect("first body")
            .1,
        "readable"
    );
    let mut many = b"Content-Type: multipart/mixed; boundary=B\n\n".to_vec();
    for _ in 0..MAX_PARTS + 4 {
        many.extend_from_slice(b"--B\n\npart\n");
    }
    many.extend_from_slice(b"--B--\n");
    let mail = parse(&many).expect("bounded part count");
    assert!(mail.issues.contains(&Issue::StructureLimit));
    assert_eq!(mail.root.subparts.len(), MAX_PARTS - 1);
}

#[test]
fn malformed_headers_stay_with_their_part_and_text_is_bounded() {
    let raw = b"Content-Type: multipart/mixed; boundary=B\n\n--B\n\rbad\n\nignored\n--B\n\nvisible\n--B--\n";
    let mail = parse(raw).expect("intact sibling");
    assert!(mail.issues.contains(&Issue::InvalidPart));
    assert_eq!(
        decoded_body(&mail.root, "text/plain", &mut Vec::new())
            .expect("visible sibling")
            .1,
        "visible"
    );
    let mut large = b"\n".to_vec();
    large.resize(MAX_TEXT + 2, b'x');
    let mut mail = parse(&large).expect("bounded body");
    assert!(text(&mail.root, &mut mail.issues).is_none());
    assert!(mail.issues.contains(&Issue::TextLimit));
    assert!(parse(&vec![0; MAX_DOCUMENT + 1]).is_err());
}

#[test]
fn corrupt_preferred_alternative_falls_back_to_earlier_valid_body() {
    let raw = b"Subject: Alternatives\r\nContent-Type: multipart/alternative; boundary=B\r\n\r\n--B\r\nContent-Type: text/html\r\n\r\n<b>readable</b>\r\n--B\r\nContent-Type: text/html\r\nContent-Transfer-Encoding: base64\r\n\r\n!!!!\r\n--B--\r\n";
    let message = crate::entities::message::Message::parse(raw).expect("recover alternative");
    assert!(message.text.contains("readable"));
    assert!(message.issues.contains(&Issue::InvalidText));
    assert_eq!(&*message.raw, raw);
    assert!(
        crate::features::render::document(raw, false)
            .expect("same original view")
            .contains("readable")
    );
}

#[test]
fn oversized_cid_canvas_degrades_without_losing_body_or_attachment() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use image::{ImageBuffer, ImageFormat, Rgba};
    let src = ImageBuffer::from_pixel(8193, 1, Rgba([0u8, 0, 0, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    src.write_to(&mut out, ImageFormat::Png)
        .expect("over-limit narrow image");
    let encoded = STANDARD.encode(out.into_inner());
    let raw = format!(
        "Content-Type: multipart/related; boundary=parts\r\n\r\n--parts\r\nContent-Type: text/html\r\n\r\n<p>receipt</p><img src='cid:x' alt='oversized'>\r\n--parts\r\nContent-Type: image/png\r\nContent-ID: <x>\r\nContent-Transfer-Encoding: base64\r\n\r\n{encoded}\r\n--parts--\r\n"
    );
    let mail = crate::entities::message::Message::parse(raw.as_bytes()).expect("mail");
    assert!(mail.images.is_empty());
    assert!(mail.issues.contains(&Issue::ImageLimit));
    assert_eq!(mail.attachments.len(), 1);
    let doc = crate::features::render::document(raw.as_bytes(), false).expect("rendered");
    assert!(doc.contains("oversized") && doc.contains("receipt"));
    assert!(!doc.contains("data:image"));
}

#[test]
fn nested_document_keeps_its_headers_and_has_a_finite_open_depth() {
    use crate::entities::message::Message;
    let raw = b"From: nested@example.test\r\nSubject: enclosed\r\n\r\nbody";
    let mail = Message::nested(raw, 7).expect("last allowed level");
    assert_eq!(mail.nesting, 8);
    assert_eq!(mail.subject, "enclosed");
    assert_eq!(&*mail.raw, raw);
    assert!(Message::nested(raw, mail.nesting).is_err());
}
