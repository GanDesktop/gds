use super::*;
use std::{net::TcpListener, process::Command};
fn labels() -> Labels {
    Labels {
        lang: "zh-CN",
        from: "发件人".into(),
        to: "收件人".into(),
        cc: "抄送".into(),
        bcc: "密送".into(),
        date: "日期".into(),
        reply_to: "回复地址".into(),
        attachments: "附件".into(),
        untitled: "无主题".into(),
    }
}

#[test]
fn long_html_prints_as_searchable_pages_without_contacting_external_images() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let remote = format!("http://{}/pixel", listener.local_addr()?);
    let mut content = format!(
        "From: Mei <mei@example.test>\r\nTo: Lin <lin@example.test>\r\nSubject: Field notes\r\nDate: Tue, 17 Nov 2026 14:10:00 +0800\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<h1>观测日志</h1><img alt='观测站' src='{remote}'><blockquote>Quoted first observation</blockquote><table><tr><td>East</td><td>128</td></tr></table>"
    );
    for i in 0..100 {
        content.push_str(&format!("<p>Station {i:03} · 日期与光照记录。</p>"));
    }
    content.push_str("<a href='https://docs.example.test/final'>Appendix</a>\r\n--m\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=night-log.txt\r\n\r\noriginal-only-attachment-payload\r\n--m--\r\n");
    let file = render(
        [Ok(content.into_bytes().into())],
        "Field notes",
        labels(),
        &Scope::default(),
    )?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pages.pdf");
    fs::write(&path, &file.bytes)?;
    let text = Command::new("pdftotext")
        .args(["-layout"])
        .arg(&path)
        .arg("-")
        .output()?;
    ensure!(text.status.success(), "PDF text extraction failed");
    let text = String::from_utf8(text.stdout)?;
    assert!(text.split('\u{c}').filter(|p| !p.trim().is_empty()).count() > 1);
    for word in [
        "Field notes",
        "mei@example.test",
        "lin@example.test",
        "2026",
        "观测日志",
        "Quoted first observation",
        "East",
        "128",
        "Station 000",
        "Station 099",
        "https://docs.example.test/final",
        "night-log.txt",
    ] {
        assert!(text.contains(word), "Missing {word} in PDF");
    }
    assert!(!text.contains("original-only-attachment-payload"));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    Ok(())
}

#[test]
fn related_image_is_embedded_in_printed_pdf() -> Result<()> {
    let raw = concat!(
        "Content-Type: multipart/related; boundary=parts\r\n\r\n",
        "--parts\r\nContent-Type: text/html\r\n\r\n<p>River station</p><img src='cid:station%40local'>\r\n",
        "--parts\r\nContent-Type: image/png\r\nContent-ID: <station@local>\r\n",
        "Content-Transfer-Encoding: base64\r\n\r\niVBORw0KGgoAAAANSUhEUgAAAAwAAAAICAIAAABChommAAAAEUlEQVR4nGMQr6gkiBhGFQEAG79jASSNqnUAAAAASUVORK5CYII=\r\n--parts--\r\n"
    );
    let file = render(
        [Ok(raw.as_bytes().into())],
        "Station",
        labels(),
        &Scope::default(),
    )?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("station.pdf");
    fs::write(&path, &file.bytes)?;
    let images = Command::new("pdfimages").arg("-list").arg(&path).output()?;
    ensure!(images.status.success(), "Could not inspect PDF images");
    assert!(String::from_utf8(images.stdout)?.lines().any(|line| {
        line.split_whitespace()
            .skip(2)
            .take(3)
            .eq(["image", "12", "8"])
    }));
    Ok(())
}
