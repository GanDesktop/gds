//! Calendar collection metadata and semantic color palette types.

use super::{CalendarId, ModelError};
use std::fmt;
use std::str::FromStr;

/// Where a collection's events come from; decides whether it can be edited and refreshed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceKind {
    LocalVdir,
    WebcalFeed,
    ImportedIcs,
}

/// Semantic palette slot. The UI maps each role to `--gds-calendar-<role>` tokens so a
/// collection reads correctly in both Light and Dark themes regardless of its raw hex.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaletteRole {
    Blue,
    Teal,
    Green,
    Amber,
    Orange,
    Red,
    Pink,
    Purple,
    Graphite,
}

impl PaletteRole {
    pub const ALL: [Self; 9] = [
        Self::Blue,
        Self::Teal,
        Self::Green,
        Self::Amber,
        Self::Orange,
        Self::Red,
        Self::Pink,
        Self::Purple,
        Self::Graphite,
    ];

    /// Token suffix (`blue`, `teal`, ...) for `--gds-calendar-<name>` custom properties.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Blue => "blue",
            Self::Teal => "teal",
            Self::Green => "green",
            Self::Amber => "amber",
            Self::Orange => "orange",
            Self::Red => "red",
            Self::Pink => "pink",
            Self::Purple => "purple",
            Self::Graphite => "graphite",
        }
    }

    /// Reference swatch used both as the default hex for new collections and to snap arbitrary
    /// vdir `color` files onto the nearest semantic role.
    #[must_use]
    pub fn reference(self) -> Rgb {
        let (r, g, b) = match self {
            Self::Blue => (0x3B, 0x82, 0xF6),
            Self::Teal => (0x14, 0xB8, 0xA6),
            Self::Green => (0x22, 0xC5, 0x5E),
            Self::Amber => (0xF5, 0x9E, 0x0B),
            Self::Orange => (0xF9, 0x73, 0x16),
            Self::Red => (0xEF, 0x44, 0x44),
            Self::Pink => (0xEC, 0x48, 0x99),
            Self::Purple => (0x8B, 0x5C, 0xF6),
            Self::Graphite => (0x64, 0x74, 0x8B),
        };
        Rgb { r, g, b }
    }

    #[must_use]
    pub fn nearest(color: Rgb) -> Self {
        let distance = |role: &Self| {
            let reference = role.reference();
            let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
            d(color.r, reference.r) + d(color.g, reference.g) + d(color.b, reference.b)
        };
        Self::ALL
            .into_iter()
            .min_by_key(distance)
            .unwrap_or(Self::Blue)
    }
}

/// 24-bit sRGB color parsed from `#RRGGBB` (vdir `color` file, RFC 7986 `COLOR` hex form).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl FromStr for Rgb {
    type Err = ModelError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let invalid = || ModelError::Color(s.to_owned());
        let hex = s.trim().strip_prefix('#').ok_or_else(invalid)?;
        // vdirsyncer may store `#RRGGBBAA`; the alpha channel carries no meaning for us.
        let hex = match hex.len() {
            6 => hex,
            8 => hex.get(..6).ok_or_else(invalid)?,
            _ => return Err(invalid()),
        };
        let channel = |range: std::ops::Range<usize>| {
            hex.get(range)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(invalid)
        };
        Ok(Self {
            r: channel(0..2)?,
            g: channel(2..4)?,
            b: channel(4..6)?,
        })
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

/// Collection color: the exact stored hex plus the semantic role the UI themes with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CalendarColor {
    pub hex: Rgb,
    pub role: PaletteRole,
}

impl From<Rgb> for CalendarColor {
    fn from(hex: Rgb) -> Self {
        Self {
            hex,
            role: PaletteRole::nearest(hex),
        }
    }
}

impl From<PaletteRole> for CalendarColor {
    fn from(role: PaletteRole) -> Self {
        Self {
            hex: role.reference(),
            role,
        }
    }
}

/// A calendar (vdir collection, subscribed feed, or imported file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarCollection {
    pub id: CalendarId,
    pub display_name: String,
    pub color: CalendarColor,
    pub visible: bool,
    pub read_only: bool,
    pub source: SourceKind,
    pub description: String,
}

impl CalendarCollection {
    /// A writable, visible local vdir collection.
    #[must_use]
    pub fn local(id: CalendarId, display_name: impl Into<String>, color: CalendarColor) -> Self {
        Self {
            id,
            display_name: display_name.into(),
            color,
            visible: true,
            read_only: false,
            source: SourceKind::LocalVdir,
            description: String::new(),
        }
    }
}
