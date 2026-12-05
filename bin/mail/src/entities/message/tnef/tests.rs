use super::*;
use crate::entities::message::Message;

#[test]
fn appointment_named_properties_survive_mime_and_preserve_plain_text() -> Result<()> {
    let mail = Message::parse(include_bytes!(
        "../../../../tests/fixtures/tnef-meeting.eml"
    ))?;
    assert!(mail.has_plain_part && mail.text.contains("plain-text alternative"));
    assert_eq!(mail.attachments.len(), 1);
    let envelope = mail.attachments[0].tnef.as_ref().expect("TNEF");
    let decoded = envelope.inspect().expect("valid TNEF");
    assert!(!decoded.partial && decoded.meeting.present());
    assert_eq!(decoded.meeting.location, "Building B · 开放会议室");
    assert_eq!(decoded.meeting.subject, "Engineering review");
    assert_eq!(
        decoded.meeting.start.map(|d| d.to_rfc3339()).as_deref(),
        Some("2026-11-02T10:30:00+00:00")
    );
    assert_eq!(
        decoded.meeting.end.map(|d| d.to_rfc3339()).as_deref(),
        Some("2026-11-02T11:15:00+00:00")
    );
    assert!(Arc::ptr_eq(&decoded, &envelope.inspect().expect("cached")));
    let mut bad = envelope.bytes.to_vec();
    bad.pop();
    let object = Envelope::new(Arc::from(bad.clone()), false);
    assert!(object.inspect().is_none());
    assert_eq!(&*object.bytes, &bad);
    Ok(())
}

#[test]
fn malformed_transfer_remains_available_as_encoded_original() -> Result<()> {
    let raw = b"Content-Type: application/ms-tnef\r\nContent-Transfer-Encoding: base64\r\n\r\nQQ!Q";
    let mail = Message::parse(raw)?;
    let package = mail.attachments[0]
        .tnef
        .as_ref()
        .expect("recognized by MIME");
    assert!(package.encoded && package.inspect().is_none());
    assert_eq!(&*package.bytes, b"QQ!Q");
    assert!(mail.attachments[0].bytes.is_err());
    Ok(())
}

fn attr(level: u8, tag: u32, value: &[u8]) -> Vec<u8> {
    let mut field = vec![level];
    field.extend(tag.to_le_bytes());
    field.extend((value.len() as u32).to_le_bytes());
    field.extend(value);
    let sum = value
        .iter()
        .fold(0_u16, |s, &b| s.wrapping_add(u16::from(b)));
    field.extend(sum.to_le_bytes());
    field
}

#[test]
fn repeated_names_empty_files_and_bad_checksums() -> Result<()> {
    let mut raw = SIGNATURE.to_vec();
    raw.extend(1_u16.to_le_bytes());
    for bytes in [&b""[..], b"second"] {
        let mut rendering = [0; 14];
        rendering[0] = 1;
        raw.extend(attr(2, 0x00069002, &rendering));
        raw.extend(attr(2, 0x0006800f, bytes));
        raw.extend(attr(2, 0x00018010, b"..\\same.txt\0"));
    }
    let body = decode(&raw)?;
    assert_eq!(body.files.len(), 2);
    assert!(body.files.iter().all(|f| f.name == "same.txt"));
    assert!(body.files[0].bytes.is_empty());
    assert_eq!(&*body.files[1].bytes, b"second");
    let mut object = [0; 14];
    object[0] = 2;
    raw.extend(attr(2, 0x00069002, &object));
    raw.extend(attr(2, 0x0006800f, b"embedded OLE"));
    let preserved = decode(&raw)?;
    assert!(preserved.partial);
    assert_eq!(preserved.files.len(), 2);
    *raw.last_mut().expect("checksum") ^= 1;
    assert!(decode(&raw).is_err());
    Ok(())
}

#[test]
fn interoperable_rtf_and_apache_poi_reference_files() -> Result<()> {
    // Independent compressed_rtf 1.0.7 vectors for the same short source,
    // available on every offline test run.
    let expected = br"{\rtf1\ansi Ciao}";
    let compressed = [
        0x17, 0, 0, 0, 0x11, 0, 0, 0, 0x4c, 0x5a, 0x46, 0x75, 0x65, 0x25, 0xf8, 0x90, 0x49, 0, 9,
        0x20, 0x43, 7, 0x30, 0x6f, 0x7d, 0x0e, 0,
    ];
    let mut uncompressed = b"\x1d\0\0\0\x11\0\0\0MELA\0\0\0\0".to_vec();
    uncompressed.extend(expected);
    assert_eq!(rtf::decode(&compressed)?, expected);
    assert_eq!(rtf::decode(&uncompressed)?, expected);
    let mut damaged = compressed;
    damaged[12] ^= 1;
    assert!(rtf::decode(&damaged).is_err());
    uncompressed[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(rtf::decode(&uncompressed).is_err());
    let Some(root) = std::env::var_os("GDS_MAIL_TNEF_SAMPLE").map(std::path::PathBuf::from) else {
        return Ok(()); // Run tests/tnef.py generate before enabling the external corpus.
    };
    let mail = Message::load(&root.join("package.eml"))?;
    let original = mail.attachments[0].tnef.as_ref().expect("package");
    assert_eq!(
        &*original.bytes,
        std::fs::read(root.join("quick-winmail.dat"))?
    );
    assert!(mail.has_plain_part);
    let decoded = original.inspect().expect("real Outlook package");
    assert!(!decoded.partial);
    assert_eq!(decoded.files.len(), 5);
    for name in [
        "quick.pdf",
        "quick.doc",
        "quick.txt",
        "quick.xml",
        "quick.html",
    ] {
        let file = decoded
            .files
            .iter()
            .find(|f| f.name == name)
            .expect("expected name");
        assert_eq!(
            &*file.bytes,
            std::fs::read(root.join("quick-contents").join(name))?,
            "{name}"
        );
    }
    let rtf = decoded.rtf.as_ref().expect("LZFu body");
    assert_eq!(
        &**rtf,
        std::fs::read(root.join("quick-contents/message.rtf"))?
    );
    let bad = Message::load(&root.join("damaged.eml"))?;
    let original = bad.attachments[0].tnef.as_ref().expect("package");
    assert!(original.inspect().is_none());
    assert_eq!(&*original.bytes, std::fs::read(root.join("damaged.dat"))?);
    Ok(())
}
