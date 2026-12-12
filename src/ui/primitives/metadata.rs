//! Application identity embedded from Cargo metadata at build time.

use std::collections::HashMap;

use zgui::reactive::{LocalStorage, StoredValue, prelude::UpdateValue};
use zgui_image::ImageBytes;

const DESKTOP_ICON_RASTER_PX: u32 = 256;

pub(crate) type DesktopIcons = StoredValue<HashMap<&'static str, Option<ImageBytes>>, LocalStorage>;

#[derive(Debug)]
pub struct Application {
    pub binary: &'static str,
    pub name: &'static str,
    pub icon: &'static str,
    pub version: &'static str,
    pub build_tag: &'static str,
    pub website: &'static str,
    pub feedback: &'static str,
    pub authors: &'static [&'static str],
    pub credits: &'static [Credit],
    pub license: &'static str,
    pub license_text: &'static str,
}

#[derive(Debug)]
pub struct Credit {
    pub name: &'static str,
    pub website: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/about.rs"));

fn rasterize_desktop_svg(svg: &str) -> Option<ImageBytes> {
    crate::ui::primitives::themed_icon::rasterize_svg_bytes(svg.as_bytes(), DESKTOP_ICON_RASTER_PX)
}

impl Application {
    /// The entry for an application registered in Cargo metadata.
    ///
    /// # Panics
    /// Panics if `binary` is not a registered target of this package.
    pub fn cargo(binary: &str) -> &'static Self {
        Self::try_cargo(binary).expect("Cargo binary has registered application metadata")
    }

    /// Look up an application registered in Cargo metadata by binary target name.
    #[must_use]
    pub fn try_cargo(binary: &str) -> Option<&'static Self> {
        APPLICATIONS
            .iter()
            .find(|application| application.binary == binary)
    }

    /// Embedded monochrome solid SVG brand artwork corresponding to [`Application::icon`].
    #[must_use]
    pub const fn artwork_svg(&self) -> Option<&'static str> {
        generated_artwork_svg(self.icon)
    }

    /// Embedded full-color desktop launcher SVG artwork corresponding to [`Application::icon`].
    #[must_use]
    pub const fn desktop_icon_svg(&self) -> Option<&'static str> {
        generated_desktop_icon_svg(self.icon)
    }

    /// Rasterized HiDPI desktop artwork. Windows in a GDS application share the image handle.
    #[must_use]
    pub fn desktop_icon_image(&self) -> Option<ImageBytes> {
        let svg = self.desktop_icon_svg()?;
        let Some(app) = crate::app::Gds::try_current() else {
            return rasterize_desktop_svg(svg);
        };
        app.ui()
            .desktop_icons
            .try_update_value(|images| {
                images
                    .entry(self.icon)
                    .or_insert_with(|| rasterize_desktop_svg(svg))
                    .clone()
            })
            .flatten()
    }
}
