//! Shared foundation for the GDS desktop applications.

extern crate self as gds;

#[cfg(feature = "app")]
pub mod app;
#[cfg(feature = "appearance")]
pub mod appearance;
#[cfg(feature = "e2e")]
pub mod e2e;
#[cfg(feature = "i18n")]
pub mod i18n;
#[cfg(feature = "persistence")]
pub mod persistence;
pub mod service;
#[cfg(feature = "ui")]
pub mod ui;

/// Formats a byte count using compact IEC binary units (`B`, `KiB`, `MiB`, `GiB`, `TiB`).
#[must_use]
pub fn format_byte_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;
    let value = bytes as f64;
    if value >= TIB {
        format!("{:.1} TiB", value / TIB)
    } else if value >= GIB {
        format!("{:.1} GiB", value / GIB)
    } else if value >= MIB {
        format!("{:.1} MiB", value / MIB)
    } else if value >= KIB {
        format!("{:.1} KiB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// Strips BiDi override and control characters, collapsing tabs/newlines into single spaces.
#[cfg(any(feature = "desktop", feature = "i18n"))]
pub(crate) fn sanitize_display_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        if matches!(
            ch,
            '\u{061C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
        ) {
            continue;
        }
        if matches!(ch, '\n' | '\r' | '\t') {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        if ch.is_control() {
            continue;
        }
        prev_space = ch == ' ';
        out.push(ch);
    }
    out.trim().to_owned()
}
