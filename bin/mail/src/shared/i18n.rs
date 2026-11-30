//! Register the application's language resources together with the suite's common controls.
use gds::i18n::{Catalog, Error, Language};

pub(crate) fn catalog(language: Language) -> Result<Catalog, Error> {
    let resources = match language {
        Language::English => [
            include_str!("i18n/en-US.ftl"),
            include_str!("i18n/compose-en.ftl"),
            include_str!("i18n/cloud-en.ftl"),
            include_str!("i18n/smime-en.ftl"),
            include_str!("i18n/protection-en.ftl"),
            include_str!("i18n/extensions-en.ftl"),
            include_str!("i18n/schedule-en.ftl"),
            include_str!("i18n/templates-en.ftl"),
            include_str!("i18n/spelling-en.ftl"),
            include_str!("i18n/contacts-en.ftl"),
            include_str!("i18n/accounts-en.ftl"),
            include_str!("i18n/pop3-en.ftl"),
            include_str!("i18n/organize-en.ftl"),
            include_str!("i18n/download-en.ftl"),
            include_str!("i18n/archive-en.ftl"),
            include_str!("i18n/sync-en.ftl"),
            include_str!("i18n/privacy-en.ftl"),
            include_str!("i18n/diagnostics-en.ftl"),
            include_str!("i18n/guide-en.ftl"),
            include_str!("i18n/backup-en.ftl"),
            include_str!("i18n/migration-en.ftl"),
            include_str!("i18n/mailing-list-en.ftl"),
            include_str!("i18n/receipts-en.ftl"),
            include_str!("i18n/calendar-en.ftl"),
            include_str!("i18n/tnef-en.ftl"),
            include_str!("i18n/list-en.ftl"),
            include_str!("i18n/labels-en.ftl"),
            include_str!("i18n/rules-en.ftl"),
            include_str!("i18n/sieve-en.ftl"),
            include_str!("i18n/workspace-en.ftl"),
        ],
        Language::Chinese => [
            include_str!("i18n/zh-CN.ftl"),
            include_str!("i18n/compose-zh.ftl"),
            include_str!("i18n/cloud-zh.ftl"),
            include_str!("i18n/smime-zh.ftl"),
            include_str!("i18n/protection-zh.ftl"),
            include_str!("i18n/extensions-zh.ftl"),
            include_str!("i18n/schedule-zh.ftl"),
            include_str!("i18n/templates-zh.ftl"),
            include_str!("i18n/spelling-zh.ftl"),
            include_str!("i18n/contacts-zh.ftl"),
            include_str!("i18n/accounts-zh.ftl"),
            include_str!("i18n/pop3-zh.ftl"),
            include_str!("i18n/organize-zh.ftl"),
            include_str!("i18n/download-zh.ftl"),
            include_str!("i18n/archive-zh.ftl"),
            include_str!("i18n/sync-zh.ftl"),
            include_str!("i18n/privacy-zh.ftl"),
            include_str!("i18n/diagnostics-zh.ftl"),
            include_str!("i18n/guide-zh.ftl"),
            include_str!("i18n/backup-zh.ftl"),
            include_str!("i18n/migration-zh.ftl"),
            include_str!("i18n/mailing-list-zh.ftl"),
            include_str!("i18n/receipts-zh.ftl"),
            include_str!("i18n/calendar-zh.ftl"),
            include_str!("i18n/tnef-zh.ftl"),
            include_str!("i18n/list-zh.ftl"),
            include_str!("i18n/labels-zh.ftl"),
            include_str!("i18n/rules-zh.ftl"),
            include_str!("i18n/sieve-zh.ftl"),
            include_str!("i18n/workspace-zh.ftl"),
        ],
    };
    Catalog::new(language, &resources)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_locales_register_on_startup() -> Result<(), Error> {
        for locale in [Language::English, Language::Chinese] {
            catalog(locale)?;
        }
        Ok(())
    }
}
