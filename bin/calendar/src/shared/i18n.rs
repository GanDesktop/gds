//! Application Fluent localization resources for GDS Calendar.

pub use gds::i18n::{Catalog, Language};

pub fn catalog(language: Language) -> Result<Catalog, gds::i18n::Error> {
    Catalog::new(language, &[resource_for(language)])
}

pub fn resource_for(language: Language) -> &'static str {
    match language {
        Language::English => include_str!("i18n/assets/en-US/app.ftl"),
        Language::Chinese => include_str!("i18n/assets/zh-CN/app.ftl"),
    }
}
