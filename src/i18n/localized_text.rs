//! Serde-friendly localized string supporting both a plain string shorthand (`"Label"`) and an
//! explicit locale table (`{ default = "Label", "zh-CN" = "标签" }`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Display text parsed from either a plain string or a locale-keyed map.
///
/// When deserialized from TOML/JSON:
/// - `"Open"` becomes [`Self::Plain`], acting as the default text for every locale.
/// - `{ default = "Open", "zh-CN" = "打开" }` becomes [`Self::Localized`], resolved against an
///   ordered list of preferred locales with fallback to `"default"`, `"en"`, `"en-US"`, or the
///   first non-empty entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LocalizedText {
    Plain(String),
    Localized(BTreeMap<String, String>),
}

impl LocalizedText {
    /// Resolve the best non-empty sanitized text for `locales` (ordered by preference, accepting
    /// both BCP-47 `zh-CN` and POSIX `zh_CN` forms).
    #[must_use]
    pub fn resolve(&self, locales: &[String]) -> Option<String> {
        match self {
            Self::Plain(raw) => {
                let clean = crate::sanitize_display_text(raw);
                (!clean.is_empty()).then_some(clean)
            }
            Self::Localized(map) => {
                let normalized: Vec<(String, String)> = map
                    .iter()
                    .filter_map(|(key, value)| {
                        let clean = crate::sanitize_display_text(value);
                        if clean.is_empty() {
                            return None;
                        }
                        let norm_key = key.trim().replace('-', "_").to_ascii_lowercase();
                        (!norm_key.is_empty()).then_some((norm_key, clean))
                    })
                    .collect();

                for locale in locales {
                    let wanted = locale.trim().replace('-', "_").to_ascii_lowercase();
                    if let Some((_, text)) = normalized.iter().find(|(k, _)| *k == wanted) {
                        return Some(text.clone());
                    }
                }
                for locale in locales {
                    let wanted = locale.trim().replace('-', "_").to_ascii_lowercase();
                    let base = wanted.split_once('@').map_or(wanted.as_str(), |(b, _)| b);
                    let mut prefix = base.split_once('.').map_or(base, |(b, _)| b);
                    while let Some((parent, _)) = prefix.rsplit_once('_') {
                        if !parent.is_empty()
                            && let Some((_, text)) = normalized.iter().find(|(k, _)| k == parent)
                        {
                            return Some(text.clone());
                        }
                        prefix = parent;
                    }
                }
                for fallback_key in ["default", "en", "en_us"] {
                    if let Some((_, text)) = normalized.iter().find(|(k, _)| k == fallback_key) {
                        return Some(text.clone());
                    }
                }
                normalized.first().map(|(_, text)| text.clone())
            }
        }
    }

    /// Whether this text contains at least one non-empty sanitized translation.
    #[must_use]
    pub fn has_content(&self) -> bool {
        self.resolve(&[]).is_some()
    }
}

impl From<String> for LocalizedText {
    fn from(value: String) -> Self {
        Self::Plain(value)
    }
}

impl From<&str> for LocalizedText {
    fn from(value: &str) -> Self {
        Self::Plain(value.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::LocalizedText;

    #[test]
    fn resolves_plain_and_localized_forms_with_sanitization() {
        let plain = LocalizedText::from("  Hello\t\n\u{202E}World  ");
        assert!(plain.has_content());
        assert_eq!(
            plain.resolve(&["zh-CN".to_owned()]).as_deref(),
            Some("Hello World")
        );

        let mut map = std::collections::BTreeMap::new();
        map.insert("default".to_owned(), "Image Tools".to_owned());
        map.insert("zh-CN".to_owned(), "图像工具".to_owned());
        let localized = LocalizedText::Localized(map);

        assert_eq!(
            localized
                .resolve(&["zh_CN".to_owned(), "zh".to_owned()])
                .as_deref(),
            Some("图像工具")
        );
        assert_eq!(
            localized.resolve(&["fr_FR".to_owned()]).as_deref(),
            Some("Image Tools")
        );

        let empty = LocalizedText::from(" \u{202E}\n ");
        assert!(!empty.has_content());
        assert_eq!(empty.resolve(&[]), None);
    }

    #[test]
    fn falls_back_to_parent_language_subtag_without_breaking_exact_precedence() {
        let mut map = std::collections::BTreeMap::new();
        map.insert("default".to_owned(), "Default".to_owned());
        map.insert("zh".to_owned(), "中文".to_owned());
        map.insert("zh-Hans".to_owned(), "简体".to_owned());
        let localized = LocalizedText::Localized(map);

        assert_eq!(
            localized.resolve(&["zh-TW".to_owned()]).as_deref(),
            Some("中文")
        );
        assert_eq!(
            localized.resolve(&["zh-Hans-CN".to_owned()]).as_deref(),
            Some("简体")
        );

        let mut modifier_map = std::collections::BTreeMap::new();
        modifier_map.insert("sr@latin".to_owned(), "Latin".to_owned());
        modifier_map.insert("sr".to_owned(), "Cyrillic".to_owned());
        let modifier_text = LocalizedText::Localized(modifier_map);
        assert_eq!(
            modifier_text
                .resolve(&[
                    "sr_RS@latin".to_owned(),
                    "sr_RS".to_owned(),
                    "sr@latin".to_owned(),
                    "sr".to_owned(),
                ])
                .as_deref(),
            Some("Latin")
        );
    }
}
