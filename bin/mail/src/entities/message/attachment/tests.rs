use super::filename::{parameter, safe_name};
use crate::entities::message::Message;

const RAW: &[u8] = concat!(
    "From: reader@example.test\r\nX-Repeat: first\r\nX-Repeat: second\r\n",
    "X-Fold: line\r\n  continued\r\nContent-Type: multipart/mixed; boundary=M\r\n\r\n",
    "--M\r\nContent-Type: multipart/related; boundary=R; start=\"<body>\"\r\n\r\n",
    "--R\r\nContent-Type: image/png\r\nContent-ID: <logo>\r\nContent-Transfer-Encoding: base64\r\n\r\nAP+A\r\n",
    "--R\r\nContent-Type: text/html; name=body.html\r\nContent-ID: <body>\r\n\r\n<p>Message</p>\r\n--R--\r\n",
    "--M\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=copy.bin\r\n",
    "Content-Transfer-Encoding: base64\r\n\r\nAP+A\r\n",
    "--M\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=copy.bin\r\n",
    "Content-Transfer-Encoding: quoted-printable\r\n\r\n=00=01=FE\r\n",
    "--M\r\nContent-Type: message/rfc822\r\nContent-Disposition: attachment\r\n\r\nFrom: nested@example.test\r\n\r\nNested\r\n",
    "--M--\r\n"
).as_bytes();

#[test]
fn mime_positions_preserve_inline_and_duplicate_bytes_and_attached_mail() {
    let mail = Message::parse(RAW).expect("parse nested MIME");
    assert_eq!(mail.attachments.len(), 4);
    let a = &mail.attachments;
    assert_eq!(a[0].part, "1.1.1");
    assert!(a[0].inline);
    assert_eq!(a[0].mime, "image/png");
    assert_eq!(a[1].name, a[2].name);
    assert_ne!(a[1].part, a[2].part);
    assert!(!a[1].inline);
    assert_eq!(&**a[1].bytes.as_ref().expect("base64"), &[0, 255, 128]);
    assert_eq!(
        &**a[2].bytes.as_ref().expect("quoted printable"),
        &[0, 1, 254]
    );
    assert_eq!(a[3].mime, "message/rfc822");
    assert!(
        a[3].bytes
            .as_ref()
            .expect("nested message")
            .starts_with(b"From: nested@example.test\r\n\r\nNested")
    );
    assert!(mail.html.is_some());
    assert_eq!(&*mail.raw, RAW);
    assert_eq!(
        mail.headers(),
        &RAW[..RAW
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("header separator")
            + 4]
    );
}

#[test]
fn filenames_preserve_quoted_delimiters_and_extended_charset_across_folds() {
    assert_eq!(
        parameter(
            r#"attachment; filename="notes; \"revised\".txt""#,
            "filename"
        )
        .as_deref(),
        Some("notes; \"revised\".txt")
    );
    assert_eq!(
        parameter(
            "attachment; filename=backup.pdf; filename*1*=%B8.pdf; filename*0*=UTF-8''%E6%9B",
            "filename"
        )
        .as_deref(),
        Some("書.pdf")
    );
    assert_eq!(
        parameter("attachment; filename*=iso-8859-1''caf%E9.pdf", "filename").as_deref(),
        Some("café.pdf")
    );
    assert_eq!(safe_name("../nested/report.txt", "part.bin"), "report.txt");
    assert_eq!(safe_name("..", "part.bin"), "part.bin");
    assert_eq!(safe_name(".env", "part.bin"), ".env");
}

#[test]
fn broken_attachment_still_allows_reading_and_exporting_the_original() {
    let eml = b"Subject: broken\nContent-Type: multipart/mixed; boundary=x\n\n--x\nContent-Type: text/plain\n\nvalid body\n--x\nContent-Disposition: attachment; filename=x\nContent-Transfer-Encoding: base64\n\n?????\n--x--\n";
    let message = Message::parse(eml).expect("readable mail");
    assert!(message.text.contains("valid body"));
    assert!(message.attachments[0].bytes.is_err());
    assert_eq!(&*message.raw, eml);
}

#[test]
fn a_message_with_only_an_attachment_remains_readable() {
    let raw = b"Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=test.pdf\r\n\r\n%PDF";
    let message = Message::parse(raw).expect("attachment-only mail");
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(
        &**message.attachments[0].bytes.as_ref().expect("PDF bytes"),
        b"%PDF"
    );
}
