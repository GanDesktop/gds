use super::*;
use gds::i18n::Language;

#[test]
fn every_topic_and_official_link_has_both_languages() -> anyhow::Result<()> {
    for language in [Language::Chinese, Language::English] {
        let catalog = crate::shared::i18n::catalog(language)?;
        for key in ["mail-guide-categories", "mail-guide-related"] {
            assert!(catalog.text(key).is_some(), "{key}");
        }
        for group in CATEGORIES {
            assert!(catalog.text(group.label).is_some());
            assert!(group.contains(group.first()));
            for topic in group.topics {
                assert_eq!(
                    CATEGORIES
                        .iter()
                        .filter(|g| g.contains(Page::Article(*topic)))
                        .count(),
                    1
                );
                for suffix in ["title", "body", "next"] {
                    let id = format!("mail-guide-{}-{suffix}", topic.id());
                    assert!(catalog.text(&id).is_some_and(|s| !s.is_empty()), "{id}");
                }
                for &(label, source) in topic.sources() {
                    assert!(catalog.text(label).is_some());
                    assert_eq!(url::Url::parse(source)?.scheme(), "https");
                }
            }
        }
    }
    Ok(())
}
