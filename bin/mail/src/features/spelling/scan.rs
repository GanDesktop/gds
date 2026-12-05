use crate::entities::spelling::Settings;
use std::ops::Range;

/// Keep the byte offsets of prose in the original draft, including across CRLF and emoji.
pub(super) fn prose(body: &str, settings: &Settings) -> Vec<Range<usize>> {
    let mut ranges = vec![];
    let mut offset = 0;
    let mut fence: Option<(u8, usize)> = None;
    for raw in body.split_inclusive(['\n', '\r', '\0']) {
        let line = raw.trim_end_matches(['\n', '\r', '\0']);
        let start = offset;
        offset += raw.len();
        let trimmed = line.trim_start();
        if settings.skip_quotes && trimmed.starts_with('>') {
            continue;
        }
        if settings.skip_code {
            let marker = trimmed
                .as_bytes()
                .first()
                .copied()
                .filter(|b| matches!(b, b'`' | b'~'));
            let length = marker.map_or(0, |m| trimmed.bytes().take_while(|b| *b == m).count());
            if let Some((ch, n)) = fence {
                if marker == Some(ch) && length >= n && trimmed[length..].trim().is_empty() {
                    fence = None;
                }
                continue;
            }
            if let Some(ch) = marker.filter(|_| length >= 3) {
                fence = Some((ch, length));
                continue;
            }
            if line.starts_with("    ") || line.starts_with('\t') {
                continue;
            }
        }
        let mut begin = 0;
        if settings.skip_code {
            let mut scan = 0;
            while let Some(found) = line[scan..].find('`') {
                let left = scan + found;
                let width = line[left..].bytes().take_while(|b| *b == b'`').count();
                scan = left + width;
                let mut candidate = scan;
                while let Some(delta) = line[candidate..].find('`') {
                    let closing = candidate + delta;
                    let count = line[closing..].bytes().take_while(|b| *b == b'`').count();
                    candidate = closing + count;
                    if count == width {
                        ranges.push(start + begin..start + left);
                        begin = candidate;
                        scan = candidate;
                        break;
                    }
                }
            }
        }
        ranges.push(start + begin..start + line.len());
    }
    ranges.retain(|r| body[r.clone()].chars().any(char::is_alphabetic));
    ranges
}
