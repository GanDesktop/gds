//! System font resources shared by the desktop applications and their blocking workers.

#[cfg(any(feature = "image-engine", feature = "file-inspection"))]
mod svg;
#[cfg(any(feature = "image-engine", feature = "file-inspection"))]
pub use svg::SvgFonts;

#[cfg(all(
    feature = "appearance",
    any(target_os = "linux", target_os = "freebsd")
))]
pub(crate) mod fontconfig;

#[cfg(feature = "appearance")]
/// Native UI alias, also used if Fontconfig font discovery fails.
pub(crate) const SYSTEM_FAMILY: &str = ".SystemUIFont";
#[cfg(feature = "appearance")]
/// Virtual monospace alias used when Fontconfig discovery fails or on hosts without Fontconfig.
pub(crate) const SYSTEM_MONO_FAMILY: &str = ".ZedMono";

#[cfg(any(
    feature = "image-engine",
    feature = "file-inspection",
    all(
        feature = "appearance",
        any(target_os = "linux", target_os = "freebsd")
    )
))]
const FONTCONFIG_ENV_KEYS: [&str; 6] = [
    "HOME",
    "XDG_DATA_HOME",
    "XDG_CONFIG_HOME",
    "FONTCONFIG_FILE",
    "FONTCONFIG_PATH",
    "FONTCONFIG_SYSROOT",
];

#[cfg(all(
    any(
        feature = "appearance",
        feature = "image-engine",
        feature = "file-inspection"
    ),
    any(target_os = "linux", target_os = "freebsd")
))]
struct FontconfigStandardPaths {
    config_files: Vec<std::path::PathBuf>,
    config_dirs: Vec<std::path::PathBuf>,
    font_dirs: Vec<std::path::PathBuf>,
}

#[cfg(all(
    any(
        feature = "appearance",
        feature = "image-engine",
        feature = "file-inspection"
    ),
    any(target_os = "linux", target_os = "freebsd")
))]
fn standard_fontconfig_paths() -> FontconfigStandardPaths {
    use std::{env, path::PathBuf};

    let home = env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let config_home = env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|home| home.join(".config")));
    let data_home = env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|home| home.join(".local/share")));

    let mut config_files = vec![
        PathBuf::from("/etc/fonts/fonts.conf"),
        PathBuf::from("/etc/fonts/local.conf"),
        PathBuf::from("/usr/local/etc/fonts/fonts.conf"),
        PathBuf::from("/usr/local/etc/fonts/local.conf"),
    ];
    let mut config_dirs = vec![
        PathBuf::from("/etc/fonts"),
        PathBuf::from("/etc/fonts/conf.d"),
        PathBuf::from("/usr/local/etc/fonts"),
        PathBuf::from("/usr/local/etc/fonts/conf.d"),
    ];
    let mut font_dirs = vec![
        PathBuf::from("/usr/share/fonts"),
        PathBuf::from("/usr/local/share/fonts"),
    ];

    if let Some(config_home) = config_home {
        let user_fc = config_home.join("fontconfig");
        config_files.push(user_fc.join("fonts.conf"));
        config_dirs.push(user_fc.join("conf.d"));
        config_dirs.push(user_fc);
    }
    if let Some(data_home) = data_home {
        font_dirs.push(data_home.join("fonts"));
    }
    if let Some(home) = home {
        config_files.push(home.join(".fonts.conf"));
        font_dirs.push(home.join(".fonts"));
    }

    FontconfigStandardPaths {
        config_files,
        config_dirs,
        font_dirs,
    }
}

#[derive(Default)]
pub struct SystemFonts {
    #[cfg(all(
        feature = "appearance",
        any(target_os = "linux", target_os = "freebsd")
    ))]
    pub(crate) catalog: fontconfig::Catalog,
    #[cfg(any(feature = "image-engine", feature = "file-inspection"))]
    svg: svg::Cache,
}

scoped_tls::scoped_thread_local!(static ACTIVE: SystemFonts);

impl SystemFonts {
    /// Lend this catalog to nested synchronous calls on the current thread.
    pub fn scope<R>(&self, work: impl FnOnce() -> R) -> R {
        ACTIVE.set(self, work)
    }

    /// Standalone operations get a catalog for their duration. Repeated work can use `scope`.
    pub fn with_current<R>(work: impl FnOnce(&Self) -> R) -> R {
        if ACTIVE.is_set() {
            ACTIVE.with(work)
        } else {
            let fonts = Self::default();
            fonts.scope(|| work(&fonts))
        }
    }
}
