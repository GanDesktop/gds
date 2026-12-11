use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Scope {
    Local,
    Keyword,
    Gmail,
}
impl Scope {
    pub fn key(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Keyword => "keyword",
            Self::Gmail => "gmail",
        }
    }
    pub fn name(self, input: &str) -> Result<String> {
        let name = input.trim();
        ensure!(
            !name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control),
            "Enter a label of 1–255 bytes with no control characters"
        );
        match self {
            Self::Keyword => {
                ensure!(
                    name.bytes()
                        .all(|c| c.is_ascii_graphic() && !br#"(){%*"\]"#.contains(&c)),
                    "IMAP keywords require a single ASCII atom. Choose a local label for this name."
                );
                Ok(name.to_ascii_lowercase())
            }
            Self::Gmail => {
                ensure!(
                    !name.starts_with('\\')
                        && !name.to_ascii_lowercase().starts_with("[gmail]/")
                        && !name.to_ascii_lowercase().starts_with("[googlemail]/"),
                    "Gmail system labels are read-only in this editor"
                );
                Ok(name.to_owned())
            }
            Self::Local => Ok(name.to_owned()),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Tag {
    pub scope: Scope,
    pub name: String,
    pub color: String,
    pub pending: bool,
}
