//! Shared foundation for the GDS desktop applications.

extern crate self as gds;

#[cfg(feature = "app")]
pub mod app;
#[cfg(feature = "appearance")]
pub mod appearance;
#[cfg(feature = "i18n")]
pub mod i18n;
#[cfg(feature = "persistence")]
pub mod persistence;
pub mod service;
#[cfg(feature = "ui")]
pub mod ui;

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
