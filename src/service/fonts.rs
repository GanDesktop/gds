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
