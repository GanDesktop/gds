//! File tag associations and tag catalogue backend.
mod baloo;
pub(crate) mod x;

pub use baloo::{Baloo, Error};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    #[default]
    Baloo,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Commands {
    pub backend: Backend,
    pub control: Option<PathBuf>,
    pub kio_client: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub enabled: bool,
    #[serde(flatten)]
    pub commands: Commands,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    /// Full tag identities; never filesystem paths.
    pub tags: Vec<String>,
    pub files: Vec<PathBuf>,
}

/// Connects to the configured file tag backend.
///
/// # Errors
///
/// Returns [`Error`] when the configured backend executables are missing,
/// disabled, or fail to respond.
pub async fn connect(commands: &Commands) -> Result<Baloo, Error> {
    match commands.backend {
        Backend::Baloo => Baloo::connect(commands).await,
    }
}
