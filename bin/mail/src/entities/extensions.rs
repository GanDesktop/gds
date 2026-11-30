//! Versioned declarative actions. No executable path, network URL or mailbox traversal is exposed.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const API_VERSION: u32 = 1;
pub const MAX_MANIFEST: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    ReadHeaders,
    SendMail,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum Field {
    From,
    Subject,
    MessageId,
}
impl Field {
    pub fn name(self) -> &'static str {
        match self {
            Self::From => "From",
            Self::Subject => "Subject",
            Self::MessageId => "Message-ID",
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Action {
    ReadHeaders {
        label: String,
        fields: Vec<Field>,
    },
    SendTemplate {
        label: String,
        to: String,
        subject: String,
        body: String,
    },
}
impl Action {
    pub fn label(&self) -> &str {
        match self {
            Self::ReadHeaders { label, .. } | Self::SendTemplate { label, .. } => label,
        }
    }
    pub fn requires(&self, p: Permission) -> bool {
        match (self, p) {
            (Self::ReadHeaders { .. }, Permission::ReadHeaders)
            | (Self::SendTemplate { .. }, Permission::SendMail) => true,
            (Self::SendTemplate { to, .. }, Permission::ReadHeaders) => to == "sender",
            _ => false,
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub api_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub actions: Vec<Action>,
}
impl Package {
    pub fn compatible(&self) -> bool {
        self.api_version == API_VERSION
    }
    pub fn requests(&self, p: Permission) -> bool {
        self.actions.iter().any(|action| action.requires(p))
    }
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Metadata {
            api_version: u32,
            id: String,
            name: String,
            version: String,
        }
        ensure!(
            bytes.len() <= MAX_MANIFEST,
            "Extension manifest exceeds 64 KiB"
        );
        let meta: Metadata = serde_json::from_slice(bytes).context("Invalid extension metadata")?;
        ensure!(
            (1..=96).contains(&meta.id.len())
                && meta
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c)),
            "Invalid extension ID"
        );
        fn label(v: &str, max: usize) -> bool {
            !v.trim().is_empty() && v.len() <= max && !v.chars().any(char::is_control)
        }
        ensure!(
            label(&meta.name, 120) && label(&meta.version, 50),
            "Invalid extension name or version"
        );
        if meta.api_version != API_VERSION {
            return Ok(Self {
                api_version: meta.api_version,
                id: meta.id,
                name: meta.name,
                version: meta.version,
                actions: vec![],
            });
        }
        let package: Self = serde_json::from_slice(bytes).context("Invalid version 1 action")?;
        ensure!(
            (1..=16).contains(&package.actions.len()),
            "An extension must declare 1 to 16 actions"
        );
        let mut names = HashSet::new();
        for a in &package.actions {
            ensure!(
                label(a.label(), 120) && names.insert(a.label()),
                "Use a unique label for each action"
            );
            match a {
                Action::ReadHeaders { fields, .. } => ensure!(
                    !fields.is_empty()
                        && fields.len() == fields.iter().collect::<HashSet<_>>().len(),
                    "Select distinct supported header fields"
                ),
                Action::SendTemplate {
                    to, subject, body, ..
                } => {
                    ensure!(
                        to == "sender" || crate::shared::address::mailbox(to).is_ok(),
                        "Choose a single mailbox or the selected sender"
                    );
                    ensure!(
                        label(subject, 250)
                            && !body.trim().is_empty()
                            && body.len() <= 16 * 1024
                            && !body
                                .chars()
                                .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
                        "Invalid template subject or text"
                    );
                }
            }
        }
        Ok(package)
    }
}
#[derive(Clone, Debug)]
pub struct Headers {
    pub subject: String,
    pub from: String,
    pub address: Option<String>,
    pub id: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Preview {
    Headers(Vec<(Field, String)>),
    Mail {
        to: String,
        subject: String,
        body: String,
    },
}
impl Action {
    pub fn preview(&self, selected: Option<&Headers>) -> Result<Preview> {
        match self {
            Self::ReadHeaders { fields, .. } => {
                let h = selected.context("Open this extension from a selected message")?;
                Ok(Preview::Headers(
                    fields
                        .iter()
                        .map(|&f| {
                            (
                                f,
                                match f {
                                    Field::From => &h.from,
                                    Field::Subject => &h.subject,
                                    Field::MessageId => &h.id,
                                }
                                .clone(),
                            )
                        })
                        .collect(),
                ))
            }
            Self::SendTemplate {
                to, subject, body, ..
            } => {
                let dest = if to == "sender" {
                    selected
                        .and_then(|h| h.address.as_deref())
                        .context("The selected message needs one sender address")?
                } else {
                    to
                };
                Ok(Preview::Mail {
                    to: crate::shared::address::mailbox(dest)?,
                    subject: subject.clone(),
                    body: body.clone(),
                })
            }
        }
    }
}
