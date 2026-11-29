//! Palette providers grouped by system state, configured files and built-in data.
pub mod builtin;
pub mod custom;
mod schema;
pub(crate) mod system;
pub(crate) use super::color;

use crate::persistence::regular_file::{self, SymlinkPolicy};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use super::{Error, Mode, ModePreference, palette::Palette};

const MAX_THEME_FILE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// A TOML palette relative to the shared GDS themes directory.
    Custom(PathBuf),
    /// An embedded palette; System mode follows the native platform appearance.
    Builtin,
    /// The current desktop's palette: GNOME, KDE Plasma, Noctalia or DankMaterialShell.
    #[default]
    #[serde(alias = "dms")]
    System,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Loaded {
    pub palette: Palette,
    pub mode: Mode,
    pub source_path: Option<PathBuf>,
}

impl Source {
    /// Offer desktop following only when its palette can actually be loaded.
    /// Call when opening or refreshing settings, not on each render or slider update.
    pub fn system_available(platform: Mode) -> bool {
        Self::system_available_with_snapshot(
            platform,
            &crate::appearance::DesktopSnapshot::current(),
        )
    }

    /// Discover the system provider using the same captured desktop settings as a theme worker.
    pub fn system_available_with_snapshot(
        platform: Mode,
        desktop: &crate::appearance::DesktopSnapshot,
    ) -> bool {
        system::load_cancellable(ModePreference::System, platform, desktop, None).is_ok()
    }

    pub(super) fn source_paths(&self) -> Vec<PathBuf> {
        match self {
            Self::Builtin => Vec::new(),
            Self::Custom(path) => custom::resolve(path).into_iter().collect(),
            Self::System => system::source_paths(),
        }
    }

    /// Whether System mode is supplied by the native platform rather than the source.
    pub(super) fn uses_platform_mode(&self) -> bool {
        !matches!(self, Self::System) || system::uses_platform_mode()
    }

    /// # Errors
    /// Reports unavailable files, cancellation, or invalid provider data without substituting
    /// another source.
    pub(super) fn load_cancellable(
        &self,
        preference: ModePreference,
        platform: Mode,
        desktop: &crate::appearance::DesktopSnapshot,
        builtin: builtin::Theme,
        cancel: Option<&tokio_util::sync::CancellationToken>,
    ) -> Result<Loaded, Error> {
        match self {
            Self::Builtin => Ok(builtin::load(builtin, preference, platform)),
            Self::Custom(path) => custom::load(path, preference.resolve(platform)),
            Self::System => system::load_cancellable(preference, platform, desktop, cancel),
        }
    }
}

/// # Errors
/// Reports inaccessible, oversized, non-regular, or non-UTF-8 theme files with their path.
fn read(path: &std::path::Path) -> Result<String, Error> {
    regular_file::read_to_string_bounded(path, MAX_THEME_FILE_BYTES, SymlinkPolicy::Follow)
        .map(|read| read.contents)
        .map_err(|source| Error::Read {
            path: path.to_owned(),
            source,
        })
}
