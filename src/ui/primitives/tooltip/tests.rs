use std::time::Duration;

use super::{TOOLTIP_DELAY, wrap_tokens};

#[test]
fn tooltip_delay_and_token_wrapping_break_separators_and_16_grapheme_runs() {
    assert_eq!(TOOLTIP_DELAY, Duration::from_millis(400));
    assert_eq!(
        wrap_tokens("/home/very-long"),
        "/\u{200B}home/\u{200B}very-\u{200B}long"
    );
    assert_eq!(
        wrap_tokens("0123456789abcdefGHIJKLMNOPQRSTUVwxyz"),
        "0123456789abcdef\u{200B}GHIJKLMNOPQRSTUV\u{200B}wxyz"
    );
    assert_eq!(
        wrap_tokens("short words stay intact"),
        "short words stay intact"
    );
}
