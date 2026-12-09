//! FreeDesktop Desktop Entry 1.5 locale preference resolution and display text sanitization.

use std::{collections::HashSet, env};

#[derive(Default)]
pub(super) struct LocaleEnv<'a> {
    pub(super) preferred: Option<&'a str>,
    pub(super) language: Option<&'a str>,
    pub(super) lc_all: Option<&'a str>,
    pub(super) lc_messages: Option<&'a str>,
    pub(super) lang: Option<&'a str>,
}

/// Build the FreeDesktop Desktop Entry 1.5 locale preference chain from an
/// optional highest-priority app locale followed by POSIX environment variables
/// (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`).
#[must_use]
pub(crate) fn preferred_locales(preferred: Option<&str>) -> Vec<String> {
    let language = env::var("LANGUAGE").ok();
    let lc_all = env::var("LC_ALL").ok();
    let lc_messages = env::var("LC_MESSAGES").ok();
    let lang = env::var("LANG").ok();
    build_locale_candidates(LocaleEnv {
        preferred,
        language: language.as_deref(),
        lc_all: lc_all.as_deref(),
        lc_messages: lc_messages.as_deref(),
        lang: lang.as_deref(),
    })
}

pub(super) fn build_locale_candidates(env: LocaleEnv<'_>) -> Vec<String> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();

    if let Some(app_locale) = env.preferred {
        push_locale_variants(app_locale, &mut result, &mut seen);
    }

    let primary_posix = env
        .lc_all
        .filter(|v| !v.is_empty())
        .or_else(|| env.lc_messages.filter(|v| !v.is_empty()))
        .or_else(|| env.lang.filter(|v| !v.is_empty()));
    let is_c_locale = primary_posix.is_some_and(|v| matches!(v, "C" | "POSIX"));

    if !is_c_locale && let Some(languages) = env.language.filter(|v| !v.is_empty()) {
        for item in languages.split(':') {
            push_locale_variants(item, &mut result, &mut seen);
        }
    }

    if let Some(primary) = primary_posix
        && !is_c_locale
    {
        push_locale_variants(primary, &mut result, &mut seen);
    }

    result
}

fn push_locale_variants(raw: &str, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() || matches!(trimmed, "C" | "POSIX") {
        return;
    }
    // Accept BCP-47 tags like `zh-CN` as well as POSIX `zh_CN.UTF-8@modifier`.
    let (base_with_enc, modifier) = match trimmed.split_once('@') {
        Some((before, m)) if !m.is_empty() => (before, Some(m)),
        _ => (trimmed, None),
    };
    let base = base_with_enc
        .split_once('.')
        .map_or(base_with_enc, |(before, _)| before)
        .replace('-', "_");
    if base.is_empty() {
        return;
    }
    let (lang, country) = match base.split_once('_') {
        Some((l, c)) if !l.is_empty() && !c.is_empty() => (l, Some(c)),
        _ => (base.as_str(), None),
    };

    // Spec 1.5 order: lang_COUNTRY@MODIFIER, lang_COUNTRY, lang@MODIFIER, lang
    let mut variants = Vec::with_capacity(4);
    if let (Some(c), Some(m)) = (country, modifier) {
        variants.push(format!("{lang}_{c}@{m}"));
    }
    if let Some(c) = country {
        variants.push(format!("{lang}_{c}"));
    }
    if let Some(m) = modifier {
        variants.push(format!("{lang}@{m}"));
    }
    variants.push(lang.to_owned());

    for variant in variants {
        if seen.insert(variant.clone()) {
            out.push(variant);
        }
    }
}

pub(crate) fn sanitize_display_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        if is_bidi_override(ch) {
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

fn is_bidi_override(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
    )
}
