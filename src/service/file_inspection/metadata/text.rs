//! Text encoding, BOM, UTF-8 validity, and line-ending classification.

use super::{LineEndings, TextEncoding, TextFacts};

pub(super) fn text_facts(bytes: &[u8], truncated: bool) -> Option<TextFacts> {
    if bytes.is_empty() {
        return None;
    }
    if let Some(mark) = byte_order_mark(bytes) {
        let encoding = mark.encoding;
        let skip = mark.length;
        if encoding.is_utf8() {
            let body = bytes.get(skip..)?;
            let line_endings = if valid_utf8_sample(body, truncated) {
                line_endings(body, truncated)
            } else {
                None
            };
            return Some(TextFacts {
                encoding,
                line_endings,
            });
        }
        return Some(TextFacts {
            encoding,
            line_endings: None,
        });
    }
    if !valid_utf8_sample(bytes, truncated) {
        return None;
    }
    Some(TextFacts {
        encoding: TextEncoding::Utf8,
        line_endings: line_endings(bytes, truncated),
    })
}

struct ByteOrderMark {
    encoding: TextEncoding,
    length: usize,
}

fn byte_order_mark(bytes: &[u8]) -> Option<ByteOrderMark> {
    if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        return Some(ByteOrderMark {
            encoding: TextEncoding::Utf8Bom,
            length: 3,
        });
    }
    if bytes.starts_with(&[0xff, 0xfe, 0x00, 0x00]) {
        return Some(ByteOrderMark {
            encoding: TextEncoding::Utf32Le,
            length: 4,
        });
    }
    if bytes.starts_with(&[0x00, 0x00, 0xfe, 0xff]) {
        return Some(ByteOrderMark {
            encoding: TextEncoding::Utf32Be,
            length: 4,
        });
    }
    if bytes.starts_with(&[0xff, 0xfe]) {
        return Some(ByteOrderMark {
            encoding: TextEncoding::Utf16Le,
            length: 2,
        });
    }
    if bytes.starts_with(&[0xfe, 0xff]) {
        return Some(ByteOrderMark {
            encoding: TextEncoding::Utf16Be,
            length: 2,
        });
    }
    None
}

/// Valid UTF-8, allowing only an incomplete multi-byte sequence cut off at a truncated prefix end.
pub(super) fn valid_utf8_sample(bytes: &[u8], truncated: bool) -> bool {
    if bytes.contains(&0) {
        return false;
    }
    match std::str::from_utf8(bytes) {
        Ok(_) => true,
        Err(error) => truncated && error.error_len().is_none(),
    }
}

fn line_endings(bytes: &[u8], truncated: bool) -> Option<LineEndings> {
    let mut lf = 0u32;
    let mut crlf = 0u32;
    let mut cr = 0u32;
    let mut index = 0;
    // A carriage return on the prefix boundary may be the first half of CRLF.
    let end = if truncated && bytes.last() == Some(&b'\r') {
        bytes.len().saturating_sub(1)
    } else {
        bytes.len()
    };
    while index < end {
        match bytes[index] {
            b'\r' if bytes.get(index + 1) == Some(&b'\n') => {
                crlf += 1;
                index += 2;
            }
            b'\r' => {
                cr += 1;
                index += 1;
            }
            b'\n' => {
                lf += 1;
                index += 1;
            }
            _ => index += 1,
        }
    }
    let total = lf + crlf + cr;
    if total == 0 {
        return None;
    }
    Some(if lf > 0 && crlf == 0 && cr == 0 {
        LineEndings::Lf
    } else if crlf > 0 && lf == 0 && cr == 0 {
        LineEndings::Crlf
    } else if cr > 0 && lf == 0 && crlf == 0 {
        LineEndings::Cr
    } else {
        LineEndings::Mixed
    })
}
