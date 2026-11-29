//! Outlook's MS-OXTNEF envelope. Keep original MIME bytes and decode on explicit inspection.
mod mapi;
mod rtf;
#[cfg(test)]
mod tests;

use std::sync::{Arc, OnceLock};

use anyhow::{Result, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use encoding_rs::{Encoding, WINDOWS_1252};
use mapi::{Key, Reader};

const SIGNATURE: &[u8; 4] = &[0x78, 0x9f, 0x3e, 0x22];

#[derive(Debug)]
pub(crate) struct Envelope {
    pub bytes: Arc<[u8]>,
    pub encoded: bool,
    decoded: OnceLock<Option<Arc<Contents>>>,
}

impl Envelope {
    pub fn new(bytes: Arc<[u8]>, encoded: bool) -> Self {
        Self {
            bytes,
            encoded,
            decoded: OnceLock::new(),
        }
    }

    pub fn inspect(&self) -> Option<Arc<Contents>> {
        self.decoded
            .get_or_init(|| {
                if self.encoded {
                    return None;
                }
                decode(&self.bytes).ok().map(Arc::new)
            })
            .clone()
    }
}

pub(super) fn matches(mime: &str, name: Option<&str>, bytes: Option<&[u8]>) -> bool {
    matches!(
        mime,
        "application/ms-tnef" | "application/vnd.ms-tnef" | "application/x-tnef"
    ) || name
        .is_some_and(|n| n.eq_ignore_ascii_case("winmail.dat") || n.eq_ignore_ascii_case("win.dat"))
        || bytes.is_some_and(|d| d.starts_with(SIGNATURE))
}

#[derive(Debug)]
pub(crate) struct File {
    pub name: String,
    pub mime: String,
    pub bytes: Arc<[u8]>,
}

#[derive(Default, Debug)]
pub(crate) struct Meeting {
    pub class: String,
    pub subject: String,
    pub location: String,
    pub start: Option<DateTime<Utc>>,
    pub end: Option<DateTime<Utc>>,
}

impl Meeting {
    pub fn present(&self) -> bool {
        let class = self.class.to_ascii_lowercase();
        class.starts_with("ipm.schedule.meeting.")
            || class.starts_with("ipm.microsoft schedule.mtg")
            || class == "ipm.appointment"
            || class.starts_with("ipm.appointment.")
    }
}

#[derive(Default, Debug)]
pub(crate) struct Contents {
    pub files: Vec<File>,
    pub rtf: Option<Arc<[u8]>>,
    pub plain: String,
    pub meeting: Meeting,
    pub partial: bool,
}

#[derive(Default)]
struct Attachment<'a> {
    name: String,
    long_name: String,
    mime: String,
    payload: Option<&'a [u8]>,
    method: Option<u32>,
    ordinary: bool,
}

fn as_text(value: &[u8], kind: u16, encoding: &'static Encoding, limit: usize) -> String {
    let value = &value[..value.len().min(limit)];
    let text = if kind == 0x1f {
        encoding_rs::UTF_16LE.decode_without_bom_handling(value).0
    } else {
        encoding.decode_without_bom_handling(value).0
    };
    text.trim_end_matches('\0').to_owned()
}

fn codepage(code: u32) -> &'static Encoding {
    let label = match code {
        65001 => "utf-8".to_owned(),
        932 => "shift_jis".to_owned(),
        936 => "gbk".to_owned(),
        949 => "euc-kr".to_owned(),
        950 => "big5".to_owned(),
        28591..=28606 => format!("iso-8859-{}", code - 28590),
        _ => format!("windows-{code}"),
    };
    Encoding::for_label(label.as_bytes()).unwrap_or(WINDOWS_1252)
}

fn filetime(bytes: &[u8]) -> Option<DateTime<Utc>> {
    let ticks = u64::from_le_bytes(bytes.try_into().ok()?);
    let seconds = i64::try_from(ticks / 10_000_000).ok()? - 11_644_473_600;
    DateTime::from_timestamp(seconds, ((ticks % 10_000_000) * 100) as u32)
}

fn legacy_time(data: &[u8]) -> Option<DateTime<Utc>> {
    let mut fields = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&x| u32::from(u16::from_le_bytes(x)));
    let date = NaiveDate::from_ymd_opt(
        i32::try_from(fields.next()?).ok()?,
        fields.next()?,
        fields.next()?,
    )?;
    Some(
        date.and_hms_opt(fields.next()?, fields.next()?, fields.next()?)?
            .and_utc(),
    )
}

impl<'a> Attachment<'a> {
    fn finish(self, contents: &mut Contents) {
        let Some(bytes) = self
            .payload
            .filter(|_| self.ordinary && self.method.is_none_or(|method| method == 1))
        else {
            contents.partial = true;
            return;
        };
        let name = if self.long_name.is_empty() {
            &self.name
        } else {
            &self.long_name
        };
        contents.files.push(File {
            name: super::safe_name(
                name,
                &format!("attachment-{}.bin", contents.files.len() + 1),
            ),
            mime: if self.mime.is_empty() {
                "application/octet-stream".into()
            } else {
                self.mime
            },
            bytes: Arc::from(bytes),
        });
    }
}

fn decode(bytes: &[u8]) -> Result<Contents> {
    let mut reader = Reader(bytes);
    ensure!(reader.take(4)? == SIGNATURE, "not TNEF");
    reader.word()?; // legacy attachment key
    ensure!(!reader.0.is_empty(), "missing TNEF attributes");
    let mut result = Contents::default();
    let mut current: Option<Attachment<'_>> = None;
    let mut encoding = WINDOWS_1252;
    let mut rich = None;
    let mut count = 0;
    while !reader.0.is_empty() {
        count += 1;
        ensure!(count <= 32_768, "too many TNEF attributes");
        let level = reader.take(1)?[0];
        let attribute = reader.word()?;
        reader.word()?; // legacy data type
        let len = reader.dword()? as usize;
        let data = reader.take(len)?;
        let sum = data
            .iter()
            .fold(0_u16, |n, &b| n.wrapping_add(u16::from(b)));
        ensure!(sum == reader.word()?, "invalid TNEF checksum");
        ensure!(matches!(level, 1 | 2), "invalid TNEF level");
        match (level, attribute) {
            (1, 0x9007) => {
                encoding = codepage(Reader(data).dword()?);
            }
            (1, 0x8008) => result.meeting.class = as_text(data, 0x1e, encoding, 512),
            (1, 0x8004) => result.meeting.subject = as_text(data, 0x1e, encoding, 4096),
            (1, 0x800c) => result.plain = as_text(data, 0x1e, encoding, 64 * 1024),
            (1, 0x0006) => result.meeting.start = legacy_time(data),
            (1, 0x0007) => result.meeting.end = legacy_time(data),
            (1, 0x9003) => {
                let parsed = mapi::values(data, |key, kind, value| {
                    match (key, kind) {
                        (Key::Tagged(0x001a), 0x1e | 0x1f) => {
                            result.meeting.class = as_text(value, kind, encoding, 512)
                        }
                        (Key::Tagged(0x0037), 0x1e | 0x1f) => {
                            result.meeting.subject = as_text(value, kind, encoding, 4096)
                        }
                        (Key::Tagged(0x1000), 0x1e | 0x1f) => {
                            result.plain = as_text(value, kind, encoding, 64 * 1024)
                        }
                        (Key::Tagged(0x1009), 0x0102) => rich = Some(value),
                        (Key::Appointment(0x8208), 0x1e | 0x1f) => {
                            result.meeting.location = as_text(value, kind, encoding, 4096)
                        }
                        (Key::Appointment(0x820d), 0x40) => result.meeting.start = filetime(value),
                        (Key::Appointment(0x820e), 0x40) => result.meeting.end = filetime(value),
                        _ => {}
                    }
                    Ok(())
                });
                result.partial |= parsed.is_err();
            }
            (2, 0x9002) => {
                if let Some(previous) = current.take() {
                    previous.finish(&mut result);
                }
                ensure!(result.files.len() < 256, "too many attachments");
                // Preserve OLE and MacBinary components in their original container.
                current = Some(Attachment {
                    ordinary: data.len() == 14 && data[..2] == [1, 0] && data[10..] == [0; 4],
                    ..Attachment::default()
                });
            }
            (2, 0x800f | 0x8010 | 0x9001 | 0x9005) => {
                let file = current
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("missing attachment marker"))?;
                match attribute {
                    0x800f => file.payload = Some(data),
                    0x8010 => file.name = as_text(data, 0x1e, encoding, 1024),
                    0x9001 if file.name.is_empty() => {
                        file.name = as_text(data, 0x1e, encoding, 1024)
                    }
                    0x9005 => {
                        let parsed = mapi::values(data, |key, kind, v| {
                            match (key, kind) {
                                (Key::Tagged(0x3701), 0x0102) => file.payload = Some(v),
                                (Key::Tagged(0x3704), 0x1e | 0x1f) => {
                                    file.name = as_text(v, kind, encoding, 1024)
                                }
                                (Key::Tagged(0x3707), 0x1e | 0x1f) => {
                                    file.long_name = as_text(v, kind, encoding, 1024)
                                }
                                (Key::Tagged(0x370e), 0x1e | 0x1f) => {
                                    file.mime = as_text(v, kind, encoding, 256)
                                }
                                (Key::Tagged(0x3705), 0x3) => {
                                    file.method = Some(Reader(v).dword()?)
                                }
                                _ => {}
                            }
                            Ok(())
                        });
                        result.partial |= parsed.is_err();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if let Some(file) = current {
        file.finish(&mut result);
    }
    if let Some(packed) = rich {
        match rtf::decode(packed) {
            Ok(bytes) => result.rtf = Some(Arc::from(bytes)),
            Err(_) => result.partial = true,
        }
    }
    Ok(result)
}
