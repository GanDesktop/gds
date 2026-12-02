//! Application messages use Fluent; component translations share the same locale.

mod translate;

pub use crate::{t, t_untracked};
pub use fluent_bundle::FluentArgs;

use fluent_bundle::{FluentResource, concurrent::FluentBundle};
use fluent_syntax::ast::Entry;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
};
use thiserror::Error;
use unic_langid::LanguageIdentifier;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Language {
    #[serde(alias = "en-US")]
    English,
    #[default]
    #[serde(alias = "zh-CN")]
    Chinese,
}

impl Language {
    pub fn detect() -> Self {
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty());
        if locale.is_some_and(|value| value.starts_with("zh")) {
            Self::Chinese
        } else {
            Self::English
        }
    }

    pub fn locale(self) -> &'static str {
        match self {
            Self::English => "en-US",
            Self::Chinese => "zh-CN",
        }
    }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid bundled translation: {0}")]
    Resource(String),
    #[error("could not register translations: {0}")]
    Bundle(String),
}

/// A Fluent catalog composed of suite messages and the owning application's resources.
/// Static labels are cached in compact string storage for fast UI lookups.
pub struct Catalog {
    language: Language,
    bundle: FluentBundle<FluentResource>,
    labels: HashMap<String, Box<str>>,
    reported_missing: Mutex<HashSet<String>>,
}

impl Catalog {
    /// # Errors
    /// Returns an error for invalid Fluent or duplicate message IDs within suite or application
    /// resources.
    pub fn new(language: Language, application: &[&str]) -> Result<Self, Error> {
        let core = match language {
            Language::English => include_str!("i18n/assets/en-US/core.ftl"),
            Language::Chinese => include_str!("i18n/assets/zh-CN/core.ftl"),
        };
        let time = match language {
            Language::English => include_str!("i18n/assets/en-US/time.ftl"),
            Language::Chinese => include_str!("i18n/assets/zh-CN/time.ftl"),
        };
        let terminal = match language {
            Language::English => include_str!("i18n/assets/en-US/terminal.ftl"),
            Language::Chinese => include_str!("i18n/assets/zh-CN/terminal.ftl"),
        };
        let logs = match language {
            Language::English => include_str!("i18n/assets/en-US/logs.ftl"),
            Language::Chinese => include_str!("i18n/assets/zh-CN/logs.ftl"),
        };
        let about = match language {
            Language::English => include_str!("i18n/assets/en-US/about.ftl"),
            Language::Chinese => include_str!("i18n/assets/zh-CN/about.ftl"),
        };
        let settings = match language {
            Language::English => include_str!("i18n/assets/en-US/settings.ftl"),
            Language::Chinese => include_str!("i18n/assets/zh-CN/settings.ftl"),
        };
        let locale: LanguageIdentifier = language
            .locale()
            .parse()
            .expect("bundled locale identifiers are valid BCP 47");
        let mut bundle = FluentBundle::new_concurrent(vec![locale]);
        // Disable BiDi isolating marks before pre-formatting cached labels so
        // zero-argument lookups match runtime formatting.
        bundle.set_use_isolating(false);
        let mut ids = Vec::new();
        for source in [core, time, terminal, logs, about, settings] {
            let resource = FluentResource::try_new(source.to_owned())
                .map_err(|(_, errors)| Error::Resource(format!("{errors:?}")))?;
            ids.extend(resource.entries().filter_map(|entry| match entry {
                Entry::Message(message) => Some(message.id.name.to_owned()),
                _ => None,
            }));
            bundle
                .add_resource(resource)
                .map_err(|errors| Error::Bundle(format!("{errors:?}")))?;
        }
        let mut app_ids = HashSet::new();
        for &source in application {
            let resource = FluentResource::try_new(source.to_owned())
                .map_err(|(_, errors)| Error::Resource(format!("{errors:?}")))?;
            let mut duplicates = Vec::new();
            for entry in resource.entries() {
                if let Entry::Message(message) = entry {
                    let name = message.id.name.to_owned();
                    if !app_ids.insert(name.clone()) {
                        duplicates.push(name.clone());
                    }
                    ids.push(name);
                }
            }
            if !duplicates.is_empty() {
                return Err(Error::Bundle(format!(
                    "duplicate application message IDs: {duplicates:?}"
                )));
            }
            // Application resources may intentionally override suite defaults.
            bundle.add_resource_overriding(resource);
        }
        let mut catalog = Self {
            language,
            bundle,
            labels: HashMap::new(),
            reported_missing: Mutex::default(),
        };
        for id in ids {
            if let Some(value) = catalog.format(&id, &FluentArgs::new()) {
                catalog.labels.insert(id, value.into_boxed_str());
            }
        }
        Ok(catalog)
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn text(&self, id: &str) -> Option<&str> {
        self.labels.get(id).map(AsRef::<str>::as_ref)
    }

    pub fn format(&self, id: &str, arguments: &FluentArgs<'_>) -> Option<String> {
        let pattern = self.bundle.get_message(id)?.value()?;
        let mut errors = Vec::new();
        let text = self
            .bundle
            .format_pattern(pattern, Some(arguments), &mut errors);
        errors.is_empty().then(|| text.into_owned())
    }

    pub fn message(&self, id: &str, arguments: Option<&FluentArgs<'_>>) -> String {
        if arguments.is_none()
            && let Some(value) = self.labels.get(id)
        {
            return value.to_string();
        }
        self.format(id, arguments.unwrap_or(&FluentArgs::new()))
            .unwrap_or_else(|| {
                self.report_missing_with(id, report_missing_message);
                id.to_owned()
            })
    }

    fn report_missing_with(&self, id: &str, emit: impl FnOnce(Language, &str)) {
        let is_new = self
            .reported_missing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id.to_owned());
        if is_new {
            emit(self.language, id);
        }
    }
}

fn report_missing_message(language: Language, id: &str) {
    #[cfg(feature = "app")]
    tracing::warn!(
        id,
        locale = language.locale(),
        "missing or invalid Fluent message"
    );
    #[cfg(not(feature = "app"))]
    eprintln!(
        "Missing or invalid Fluent message ({}): {id}",
        language.locale()
    );
}

#[cfg(feature = "app")]
pub fn text(id: &str) -> String {
    crate::app::Gds::current().i18n().text(id)
}

#[cfg(feature = "app")]
pub fn text_untracked(id: &str) -> String {
    crate::app::Gds::current().i18n().text_untracked(id)
}

#[cfg(feature = "app")]
pub fn format(id: &str, arguments: Option<&FluentArgs<'_>>) -> String {
    crate::app::Gds::current().i18n().format(id, arguments)
}

#[cfg(feature = "app")]
pub fn format_untracked(id: &str, arguments: Option<&FluentArgs<'_>>) -> String {
    crate::app::Gds::current()
        .i18n()
        .format_untracked(id, arguments)
}

#[cfg(feature = "app")]
pub fn count(id: &str, count: usize) -> String {
    crate::app::Gds::current().i18n().count(id, count)
}

#[cfg(feature = "app")]
pub fn count_untracked(id: &str, count: usize) -> String {
    crate::app::Gds::current().i18n().count_untracked(id, count)
}

#[cfg(test)]
mod tests;
