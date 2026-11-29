//! mboxrd quoting is applied to lines, never to MIME parts. Byte length in our
//! envelope sender preserves a missing final newline for exact GDS round trips.
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
};
use tempfile::NamedTempFile;

fn envelope(line: &[u8]) -> bool {
    if !line.starts_with(b"From ") {
        return false;
    }
    let mut fields = line
        .split(|b| b.is_ascii_whitespace())
        .filter(|s| !s.is_empty());
    fields.next();
    fields.next().is_some()
        && fields.next().is_some_and(|s| {
            matches!(
                s,
                b"Mon" | b"Tue" | b"Wed" | b"Thu" | b"Fri" | b"Sat" | b"Sun"
            )
        })
        && fields.next().is_some_and(|s| {
            matches!(
                s,
                b"Jan"
                    | b"Feb"
                    | b"Mar"
                    | b"Apr"
                    | b"May"
                    | b"Jun"
                    | b"Jul"
                    | b"Aug"
                    | b"Sep"
                    | b"Oct"
                    | b"Nov"
                    | b"Dec"
            )
        })
        && fields
            .next()
            .is_some_and(|s| s.iter().all(u8::is_ascii_digit))
        && fields.next().is_some_and(|s| s.contains(&b':'))
}
fn from_line(line: &[u8]) -> bool {
    let start = line.iter().position(|b| *b != b'>').unwrap_or(line.len());
    line[start..].starts_with(b"From ")
}
pub(crate) fn looks_like(line: &[u8]) -> bool {
    envelope(line)
}
pub(crate) fn write_record(
    raw: impl Read,
    len: usize,
    hash: &str,
    date: &str,
    mut out: impl Write,
    running: &impl Fn() -> bool,
) -> Result<()> {
    let stamp = mailparse::dateparse(date)
        .ok()
        .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        .unwrap_or(chrono::DateTime::UNIX_EPOCH);
    let tag = hash.get(..24).context("Invalid digest")?;
    writeln!(
        out,
        "From gds+{len}+{tag}@localhost {}",
        stamp.format("%a %b %e %H:%M:%S %Y")
    )?;
    let mut reader = BufReader::new(raw);
    let mut line = Vec::new();
    let mut newline = true;
    loop {
        ensure!(running(), "Transfer cancelled");
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if from_line(&line) {
            out.write_all(b">")?;
        }
        out.write_all(&line)?;
        newline = line.ends_with(b"\n");
    }
    if !newline {
        out.write_all(b"\n")?;
    }
    out.write_all(b"\n")?;
    Ok(())
}
pub(crate) struct Records {
    reader: BufReader<File>,
    mboxrd: bool,
    offset: u64,
    envelope: Vec<u8>,
}
impl Records {
    pub(crate) fn new(file: File, start: u64) -> Result<Self> {
        Self::open(file, start, false)
    }
    /// Thunderbird's known mboxrd writer quotes body separators even when the original email has Content-Length.
    pub(crate) fn thunderbird(file: File, start: u64) -> Result<Self> {
        Self::open(file, start, true)
    }
    fn open(mut file: File, start: u64, mboxrd: bool) -> Result<Self> {
        file.seek(SeekFrom::Start(start))?;
        let mut reader = BufReader::new(file);
        let mut header = Vec::new();
        reader.read_until(b'\n', &mut header)?;
        ensure!(
            header.is_empty() || envelope(&header),
            "Invalid mbox envelope at byte {start}"
        );
        Ok(Self {
            reader,
            mboxrd,
            offset: start + header.len() as u64,
            envelope: header,
        })
    }
    pub(crate) fn next(
        &mut self,
        running: &impl Fn() -> bool,
    ) -> Result<Option<(NamedTempFile, u64)>> {
        if self.envelope.is_empty() {
            return Ok(None);
        }
        let envelope = std::mem::take(&mut self.envelope);
        let mut record = NamedTempFile::new()?;
        let mut line = Vec::new();
        let mut tail = Vec::new();
        let mut headers = true;
        let our_envelope = envelope.starts_with(b"From gds+");

        let next = loop {
            ensure!(running(), "Transfer cancelled");
            line.clear();
            let size = self.reader.read_until(b'\n', &mut line)?;
            let start = self.offset;
            self.offset += size as u64;
            if size == 0 || looks_like(&line) {
                if !matches!(tail.as_slice(), b"\n" | b"\r\n") {
                    record.write_all(&tail)?;
                }
                self.envelope = line;
                break start;
            }
            if headers {
                if matches!(line.as_slice(), b"\n" | b"\r\n") {
                    headers = false;
                } else if !self.mboxrd
                    && !our_envelope
                    && line
                        .get(..15)
                        .is_some_and(|name| name.eq_ignore_ascii_case(b"Content-Length:"))
                {
                    anyhow::bail!(
                        "Length-delimited mbox may contain unescaped separators. Import a source exported as mboxrd or EML."
                    );
                }
            }
            record.write_all(&tail)?;
            if line.starts_with(b">") && from_line(&line) {
                tail.clear();
                tail.extend_from_slice(&line[1..]);
            } else {
                std::mem::swap(&mut line, &mut tail);
            }
        };
        let marker = envelope
            .split(|b| b.is_ascii_whitespace())
            .nth(1)
            .and_then(|s| std::str::from_utf8(s).ok())
            .and_then(|s| s.strip_prefix("gds+"))
            .and_then(|s| s.strip_suffix("@localhost"))
            .and_then(|s| s.split_once('+'));
        if let Some((len, hash)) = marker
            && let Ok(len) = len.parse::<u64>()
            && hash.len() == 24
        {
            let total = record.as_file().metadata()?.len();
            if total.checked_sub(len) == Some(1) {
                record.seek(SeekFrom::Start(len))?;
                let mut byte = [0u8];
                record.read_exact(&mut byte)?;
                record.rewind()?;
                if &byte == b"\n"
                    && crate::entities::archive::stream(
                        record.as_file().take(len),
                        std::io::sink(),
                        running,
                    )?
                    .1
                    .starts_with(hash)
                {
                    record.as_file().set_len(len)?;
                }
            }
        }
        record.rewind().context("Rewind mbox record")?;
        Ok(Some((record, next)))
    }
}
