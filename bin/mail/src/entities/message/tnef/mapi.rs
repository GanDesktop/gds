//! Read MS-OXTNEF tagged and named properties without interpreting unknown values.
use anyhow::{Result, bail, ensure};

#[derive(Clone, Copy)]
pub(super) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let Some((chunk, tail)) = self.0.split_at_checked(len) else {
            bail!("short TNEF field");
        };
        self.0 = tail;
        Ok(chunk)
    }

    pub fn word(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }

    pub fn dword(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }

    fn aligned(&mut self, len: usize) -> Result<&'a [u8]> {
        let data = self.take(len)?;
        self.take((4 - len % 4) % 4)?;
        Ok(data)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Key {
    Tagged(u16),
    Appointment(u32),
    Other,
}

const APPOINTMENT: &[u8; 16] = &[
    0x02, 0x20, 0x06, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46,
];

fn key(reader: &mut Reader<'_>, tag: u16) -> Result<Key> {
    if tag < 0x8000 {
        return Ok(Key::Tagged(tag));
    }
    let guid = reader.take(16)?;
    match reader.dword()? {
        0 => {
            let id = reader.dword()?;
            Ok(if guid == APPOINTMENT {
                Key::Appointment(id)
            } else {
                Key::Other
            })
        }
        1 => {
            let len = reader.dword()? as usize;
            reader.aligned(len)?;
            Ok(Key::Other)
        }
        _ => bail!("unsupported named property"),
    }
}

pub(super) fn values<'a>(
    data: &'a [u8],
    mut consume: impl FnMut(Key, u16, &'a [u8]) -> Result<()>,
) -> Result<()> {
    let mut reader = Reader(data);
    let count = reader.dword()?;
    ensure!(count <= 32_768, "too many MAPI properties");
    for _ in 0..count {
        let wire_type = reader.word()?;
        let id = reader.word()?;
        let key = key(&mut reader, id)?;
        let kind = wire_type & !0x1000;
        let multi = wire_type & 0x1000 != 0;
        let size = match kind {
            0x0001 => Some(0),
            0x0002 | 0x000b => Some(2),
            0x0003 | 0x0004 | 0x000a => Some(4),
            0x0005..=0x0007 | 0x0014 | 0x0040 => Some(8),
            0x0048 => Some(16),
            0x0000 | 0x000d | 0x001e | 0x001f | 0x0102 => None,
            _ => bail!("unknown MAPI property type"),
        };
        let n = if multi || size.is_none() {
            reader.dword()? as usize
        } else {
            1
        };
        ensure!(n <= 32_768, "too many MAPI values");
        if let Some(size) = size {
            let data = reader.aligned(n * size)?;
            if !multi {
                consume(key, kind, data)?;
            }
        } else {
            for _ in 0..n {
                let len = reader.dword()? as usize;
                let data = reader.aligned(len)?;
                if !multi && n == 1 {
                    consume(key, kind, data)?;
                }
            }
        }
    }
    ensure!(reader.0.is_empty(), "unexpected trailing MAPI data");
    Ok(())
}
