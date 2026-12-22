//! vCalendar 1.0 (`.vcs`) to RFC 5545 iCalendar 2.0 pre-parser normalizer.
//!
//! Legacy `.vcs` exports (older Outlook, Palm, Nokia, KDE/Lotus tools) use `VERSION:1.0`,
//! Quoted-Printable inline encoding, `DCREATED`, semicolon-delimited `CATEGORIES`,
//! `STATUS:NEEDS ACTION`, compact `RRULE` tokens (`D1 #5`, `W1 MO WE FR #6`, `MP1 2+ TU #4`),
//! flat `DALARM`/`AALARM` properties, and often omit `UID`. Normalizing them to RFC 5545 text
//! lets the main parser, recurrence expander, and `VTIMEZONE` pipeline stay strictly 2.0.
use super::write::{escape_text, format_duration};
use chrono::{DateTime, NaiveDateTime, Utc};
use sha2::{Digest, Sha256};

/// Normalizes a vCalendar 1.0 payload into RFC 5545 text.
///
/// Returns `(source.to_owned(), false)` unchanged when no `VERSION:1.0` line is present.
pub(super) fn normalize_vcalendar_1_0(source: &str) -> (String, bool) {
    if !is_vcalendar_1_0(source) {
        return (source.to_owned(), false);
    }

    let logical_lines = join_qp_soft_breaks(source);
    let mut out: Vec<String> = Vec::with_capacity(logical_lines.len() + 8);
    let mut in_calendar = false;
    let mut in_event = false;
    let mut event_lines: Vec<String> = Vec::new();
    let mut event_has_uid = false;
    let mut event_dtstart: Option<VcsPoint> = None;
    let mut pending_alarms: Vec<PendingAlarm> = Vec::new();

    for line in logical_lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((key, val)) = trimmed.split_once(':') {
            let key_upper = key.trim().to_ascii_uppercase();
            let val_upper = val.trim().to_ascii_uppercase();
            if key_upper == "BEGIN" && val_upper == "VCALENDAR" {
                in_calendar = true;
                out.push("BEGIN:VCALENDAR".to_owned());
                continue;
            }
            if key_upper == "END" && val_upper == "VCALENDAR" {
                if in_event {
                    flush_event(
                        &mut out,
                        &mut event_lines,
                        &mut pending_alarms,
                        event_has_uid,
                        event_dtstart,
                    );
                    in_event = false;
                    event_has_uid = false;
                    event_dtstart = None;
                }
                in_calendar = false;
                out.push("END:VCALENDAR".to_owned());
                continue;
            }
            if in_calendar && key_upper == "BEGIN" && val_upper == "VEVENT" {
                in_event = true;
                event_lines.clear();
                pending_alarms.clear();
                event_has_uid = false;
                event_dtstart = None;
                out.push("BEGIN:VEVENT".to_owned());
                continue;
            }
            if in_event && key_upper == "END" && val_upper == "VEVENT" {
                flush_event(
                    &mut out,
                    &mut event_lines,
                    &mut pending_alarms,
                    event_has_uid,
                    event_dtstart,
                );
                in_event = false;
                event_has_uid = false;
                event_dtstart = None;
                out.push("END:VEVENT".to_owned());
                continue;
            }
        }

        if !in_calendar {
            out.push(trimmed.to_owned());
            continue;
        }

        let Some((lhs, rhs)) = trimmed.split_once(':') else {
            if in_event {
                event_lines.push(trimmed.to_owned());
            } else {
                out.push(trimmed.to_owned());
            }
            continue;
        };

        let mut parts = lhs.split(';');
        let raw_name = parts.next().unwrap_or_default().trim();
        let mut prop_name = raw_name.to_ascii_uppercase();
        let mut is_qp = false;
        let mut charset: Option<String> = None;
        let mut kept_params: Vec<&str> = Vec::new();
        for param in parts {
            let p = param.trim();
            if p.is_empty() {
                continue;
            }
            let p_upper = p.to_ascii_uppercase();
            if p_upper == "QUOTED-PRINTABLE" || p_upper == "ENCODING=QUOTED-PRINTABLE" {
                is_qp = true;
            } else if let Some(cs) = p_upper.strip_prefix("CHARSET=") {
                if let Some((_, raw_cs)) = p.split_once('=') {
                    charset = Some(raw_cs.trim().trim_matches('"').to_owned());
                } else {
                    charset = Some(cs.trim_matches('"').to_owned());
                }
            } else {
                kept_params.push(p);
            }
        }

        if prop_name == "VERSION" && rhs.trim() == "1.0" {
            out.push("VERSION:2.0".to_owned());
            continue;
        }
        if prop_name == "DCREATED" {
            prop_name = "CREATED".to_owned();
        }

        if in_event && matches!(prop_name.as_str(), "DALARM" | "AALARM") {
            let mut fields = rhs.splitn(4, ';');
            let run_time = fields.next().unwrap_or_default().trim();
            let _snooze = fields.next();
            let _repeat = fields.next();
            let raw_desc = fields.next().unwrap_or_default();
            let desc = if is_qp {
                decode_qp(raw_desc, charset.as_deref())
            } else {
                raw_desc.to_owned()
            };
            if let Some(at) = parse_vcs_point(run_time) {
                pending_alarms.push(PendingAlarm { at, desc });
            }
            continue;
        }

        let mut value = if is_qp {
            decode_qp(rhs, charset.as_deref())
        } else {
            rhs.to_owned()
        };

        match prop_name.as_str() {
            "UID" if in_event => {
                if !value.trim().is_empty() {
                    event_has_uid = true;
                }
            }
            "DTSTART" if in_event => {
                event_dtstart = parse_vcs_point(value.trim());
            }
            "CATEGORIES" => {
                if !value.contains(',') && value.contains(';') {
                    value = value
                        .split(';')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(",");
                }
            }
            "STATUS" => {
                if value.trim().eq_ignore_ascii_case("NEEDS ACTION") {
                    value = "TENTATIVE".to_owned();
                }
            }
            "RRULE" => {
                value = translate_vcs_rrule(&value);
            }
            "SUMMARY" | "DESCRIPTION" | "LOCATION" if is_qp => {
                value = escape_text(&value);
            }
            _ => {}
        }

        let mut rendered = prop_name;
        for p in kept_params {
            rendered.push(';');
            rendered.push_str(p);
        }
        rendered.push(':');
        rendered.push_str(&value);
        if in_event {
            event_lines.push(rendered);
        } else {
            out.push(rendered);
        }
    }

    if in_event {
        flush_event(
            &mut out,
            &mut event_lines,
            &mut pending_alarms,
            event_has_uid,
            event_dtstart,
        );
    }

    let mut normalized = out.join("\r\n");
    normalized.push_str("\r\n");
    (normalized, true)
}

#[derive(Clone, Copy, Debug)]
enum VcsPoint {
    Utc(DateTime<Utc>),
    Floating(NaiveDateTime),
}

struct PendingAlarm {
    at: VcsPoint,
    desc: String,
}

fn is_vcalendar_1_0(source: &str) -> bool {
    source.lines().any(|line| {
        line.trim()
            .split_once(':')
            .is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case("VERSION") && v.trim() == "1.0")
    })
}

fn line_has_qp_param(line: &str) -> bool {
    let Some((lhs, _)) = line.split_once(':') else {
        return false;
    };
    lhs.split(';').skip(1).any(|param| {
        let p = param.trim();
        p.eq_ignore_ascii_case("QUOTED-PRINTABLE")
            || p.eq_ignore_ascii_case("ENCODING=QUOTED-PRINTABLE")
    })
}

fn join_qp_soft_breaks(source: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut buf = String::new();
    let mut joining = false;
    for raw_line in source.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if joining {
            if let Some(stem) = line.strip_suffix('=') {
                buf.push_str(stem);
            } else {
                buf.push_str(line);
                lines.push(std::mem::take(&mut buf));
                joining = false;
            }
        } else if line_has_qp_param(line)
            && let Some(stem) = line.strip_suffix('=')
        {
            buf.push_str(stem);
            joining = true;
        } else {
            lines.push(line.to_owned());
        }
    }
    if joining && !buf.is_empty() {
        lines.push(buf);
    }
    lines
}

fn flush_event(
    out: &mut Vec<String>,
    event_lines: &mut Vec<String>,
    pending_alarms: &mut Vec<PendingAlarm>,
    has_uid: bool,
    dtstart: Option<VcsPoint>,
) {
    if !has_uid {
        let mut hasher = Sha256::new();
        for (idx, line) in event_lines.iter().enumerate() {
            if idx > 0 {
                hasher.update(b"\n");
            }
            hasher.update(line.as_bytes());
        }
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(16);
        for byte in &digest[..8] {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
        }
        out.push(format!("UID:vcs-{hex}@gds-calendar.local"));
    }
    out.append(event_lines);
    for alarm in pending_alarms.drain(..) {
        out.push("BEGIN:VALARM".to_owned());
        out.push("ACTION:DISPLAY".to_owned());
        let trigger = match (dtstart, alarm.at) {
            (Some(VcsPoint::Utc(start)), VcsPoint::Utc(at)) => {
                format!("TRIGGER:{}", format_duration(at - start))
            }
            (Some(VcsPoint::Floating(start)), VcsPoint::Floating(at)) => {
                format!("TRIGGER:{}", format_duration(at - start))
            }
            (_, VcsPoint::Utc(at)) => {
                format!("TRIGGER;VALUE=DATE-TIME:{}", at.format("%Y%m%dT%H%M%SZ"))
            }
            (_, VcsPoint::Floating(at)) => {
                format!("TRIGGER;VALUE=DATE-TIME:{}Z", at.format("%Y%m%dT%H%M%S"))
            }
        };
        out.push(trigger);
        let desc = alarm.desc.trim();
        let escaped = if desc.is_empty() {
            "Reminder".to_owned()
        } else {
            escape_text(desc)
        };
        out.push(format!("DESCRIPTION:{escaped}"));
        out.push("END:VALARM".to_owned());
    }
}

fn decode_qp(raw: &str, charset: Option<&str>) -> String {
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'='
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            decoded.push((hi << 4) | lo);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    let enc = charset
        .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let (text, _, _) = enc.decode(&decoded);
    text.into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_vcs_point(raw: &str) -> Option<VcsPoint> {
    let trimmed = raw.trim();
    if let Some(utc) = trimmed
        .strip_suffix('Z')
        .or_else(|| trimmed.strip_suffix('z'))
    {
        let dt = NaiveDateTime::parse_from_str(utc, "%Y%m%dT%H%M%S").ok()?;
        return Some(VcsPoint::Utc(dt.and_utc()));
    }
    NaiveDateTime::parse_from_str(trimmed, "%Y%m%dT%H%M%S")
        .ok()
        .map(VcsPoint::Floating)
}

fn translate_vcs_rrule(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.to_ascii_uppercase().contains("FREQ=") {
        return trimmed.to_owned();
    }
    let tokens: Vec<String> = trimmed
        .split_whitespace()
        .map(str::to_ascii_uppercase)
        .collect();
    let Some(first) = tokens.first() else {
        return trimmed.to_owned();
    };
    let (freq, rest) = if let Some(n) = first.strip_prefix("MP") {
        ("MONTHLY_POS", n)
    } else if let Some(n) = first.strip_prefix("MD") {
        ("MONTHLY_DAY", n)
    } else if let Some(n) = first.strip_prefix("YM") {
        ("YEARLY_MONTH", n)
    } else if let Some(n) = first.strip_prefix("YD") {
        ("YEARLY_DAY", n)
    } else if let Some(n) = first.strip_prefix('D') {
        ("DAILY", n)
    } else if let Some(n) = first.strip_prefix('W') {
        ("WEEKLY", n)
    } else {
        return trimmed.to_owned();
    };
    let interval: u32 = if rest.is_empty() {
        1
    } else {
        match rest.parse::<u32>() {
            Ok(n) if n > 0 => n,
            _ => return trimmed.to_owned(),
        }
    };

    let mut body = &tokens[1..];
    let mut end_clause: Option<String> = None;
    if let Some(last) = body.last() {
        if let Some(count_str) = last.strip_prefix('#') {
            if let Ok(count) = count_str.parse::<u32>() {
                body = &body[..body.len() - 1];
                if count > 0 {
                    end_clause = Some(format!("COUNT={count}"));
                }
            }
        } else if let Some(until) = format_vcs_until(last) {
            body = &body[..body.len() - 1];
            end_clause = Some(format!("UNTIL={until}"));
        }
    }

    let rfc_freq = match freq {
        "DAILY" => "DAILY",
        "WEEKLY" => "WEEKLY",
        "MONTHLY_POS" | "MONTHLY_DAY" => "MONTHLY",
        "YEARLY_MONTH" | "YEARLY_DAY" => "YEARLY",
        _ => return trimmed.to_owned(),
    };
    let mut parts = vec![format!("FREQ={rfc_freq}"), format!("INTERVAL={interval}")];

    match freq {
        "WEEKLY" => {
            let days: Vec<&str> = body
                .iter()
                .map(String::as_str)
                .filter(|tok| is_weekday(tok))
                .collect();
            if !days.is_empty() {
                parts.push(format!("BYDAY={}", days.join(",")));
            }
        }
        "MONTHLY_POS" => {
            let mut byday = Vec::new();
            let mut i = 0;
            while i < body.len() {
                let tok = &body[i];
                if let Some(pos) = parse_signed_pos(tok)
                    && i + 1 < body.len()
                    && is_weekday(&body[i + 1])
                {
                    byday.push(format!("{pos}{}", body[i + 1]));
                    i += 2;
                    continue;
                }
                if is_weekday(tok) {
                    byday.push(tok.clone());
                }
                i += 1;
            }
            if !byday.is_empty() {
                parts.push(format!("BYDAY={}", byday.join(",")));
            }
        }
        "MONTHLY_DAY" => {
            let nums: Vec<String> = body.iter().filter_map(|t| parse_signed_pos(t)).collect();
            if !nums.is_empty() {
                parts.push(format!("BYMONTHDAY={}", nums.join(",")));
            }
        }
        "YEARLY_MONTH" => {
            let nums: Vec<&str> = body
                .iter()
                .map(String::as_str)
                .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
                .collect();
            if !nums.is_empty() {
                parts.push(format!("BYMONTH={}", nums.join(",")));
            }
        }
        "YEARLY_DAY" => {
            let nums: Vec<String> = body.iter().filter_map(|t| parse_signed_pos(t)).collect();
            if !nums.is_empty() {
                parts.push(format!("BYYEARDAY={}", nums.join(",")));
            }
        }
        _ => {}
    }

    if let Some(end) = end_clause {
        parts.push(end);
    }
    parts.join(";")
}

fn is_weekday(tok: &str) -> bool {
    matches!(tok, "MO" | "TU" | "WE" | "TH" | "FR" | "SA" | "SU")
}

fn parse_signed_pos(tok: &str) -> Option<String> {
    if let Some(digits) = tok.strip_suffix('-') {
        digits
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .map(|n| format!("-{n}"))
    } else if let Some(digits) = tok.strip_suffix('+') {
        digits
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .map(|n| n.to_string())
    } else {
        tok.parse::<i32>()
            .ok()
            .filter(|n| *n != 0)
            .map(|n| n.to_string())
    }
}

fn format_vcs_until(tok: &str) -> Option<String> {
    if tok.len() == 8 && tok.bytes().all(|b| b.is_ascii_digit()) {
        return Some(tok.to_owned());
    }
    if tok.len() == 16 && tok.ends_with('Z') && parse_vcs_point(tok).is_some() {
        return Some(tok.to_owned());
    }
    if tok.len() == 15 && parse_vcs_point(tok).is_some() {
        return Some(format!("{tok}Z"));
    }
    None
}
