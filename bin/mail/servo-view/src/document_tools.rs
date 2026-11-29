//! Host-supplied operations on the sanitized document. Message scripts remain disabled.
use servo::{JSValue, WebView};

use super::{Output, emit};

pub(super) fn install(page: u64, view: &WebView) {
    let script = r#"(() => {
        const pictures = document.querySelectorAll('img[data-gds-picture]');
        for (const image of pictures) {
            if (image.closest('a[href]')) continue;
            image.tabIndex = 0;
            image.setAttribute('role', 'button');
            image.style.cursor = 'zoom-in';
            const open = () => { location.href = 'https://gds-mail-link.invalid/picture/' + image.getAttribute('data-gds-picture'); };
            image.addEventListener('mousedown', ev => ev.preventDefault());
            image.addEventListener('click', open);
            image.addEventListener('keydown', ev => {
                if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); open(); }
            });
        }
    })()"#;
    view.evaluate_javascript(script, move |result| {
        if result.is_ok() {
            let _ = emit(page, &Output::DocumentTools, &[]);
        }
    });
}

pub(super) fn find(page: u64, view: &WebView, revision: u64, query: String, ordinal: i64) {
    let query = serde_json::Value::String(query);
    let script = format!(
        "JSON.stringify(({})({query},{ordinal}))",
        include_str!("find.js")
    );
    view.evaluate_javascript(script, move |result| {
        if let Ok(JSValue::String(answer)) = result
            && let Ok([current, total]) = serde_json::from_str::<[usize; 2]>(&answer)
        {
            let _ = emit(
                page,
                &Output::Found {
                    revision,
                    current,
                    total,
                },
                &[],
            );
        }
    });
}
