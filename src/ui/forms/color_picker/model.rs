//! RGB/HSV color conversions, hex parsing, and barycentric HSV wheel hit-testing.

use std::f64::consts::TAU;

use zgui::elements::kurbo::Vec2;

pub(super) const TRIANGLE: f64 = 0.73;
pub(super) const RING_INNER: f64 = 0.80;

/// 24-bit sRGB color value shared across [`super::ColorSwatchGroup`] and [`super::ColorPicker`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    #[must_use]
    pub const fn from_u32(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
        }
    }

    #[must_use]
    pub const fn to_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    /// Formats the color as an uppercase `#RRGGBB` CSS hex literal.
    #[must_use]
    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// Parses `#RRGGBB` or `RRGGBB` (case-insensitive).
    #[must_use]
    pub fn parse_hex(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
        if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let rgb = u32::from_str_radix(hex, 16).ok()?;
        Some(Self::from_u32(rgb))
    }

    /// Returns WCAG 2.1 linearized relative luminance in `0.0..=1.0` for selecting contrasting foreground ink.
    #[must_use]
    pub fn relative_luminance(self) -> f32 {
        fn linear(channel: u8) -> f32 {
            let s = f32::from(channel) / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b)
    }

    /// Returns `true` when dark ink (`#111111`) provides higher WCAG contrast than white (`#FFFFFF`).
    #[must_use]
    pub fn is_light(self) -> bool {
        self.relative_luminance() > 0.1791
    }

    /// Returns a high-contrast static ink hex color (`#111111` or `#FFFFFF`) suited for this swatch fill.
    #[must_use]
    pub fn contrasting_ink_hex(self) -> &'static str {
        if self.is_light() {
            "#111111"
        } else {
            "#FFFFFF"
        }
    }
}

/// Curated default swatches modeled after GPUI Kit's featured palette.
pub const DEFAULT_SWATCHES: &[(&str, RgbColor)] = &[
    ("Blue", RgbColor::from_u32(0x3B82F6)),
    ("Purple", RgbColor::from_u32(0x8B5CF6)),
    ("Pink", RgbColor::from_u32(0xEC4899)),
    ("Red", RgbColor::from_u32(0xEF4444)),
    ("Orange", RgbColor::from_u32(0xF97316)),
    ("Amber", RgbColor::from_u32(0xF59E0B)),
    ("Green", RgbColor::from_u32(0x22C55E)),
    ("Teal", RgbColor::from_u32(0x14B8A6)),
    ("Cyan", RgbColor::from_u32(0x06B6D4)),
    ("Slate", RgbColor::from_u32(0x64748B)),
];

/// Named swatch option for [`super::ColorSwatchGroup`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorSwatchOption {
    pub color: RgbColor,
    pub label: String,
}

impl ColorSwatchOption {
    #[must_use]
    pub fn new(color: RgbColor, label: impl Into<String>) -> Self {
        Self {
            color,
            label: label.into(),
        }
    }
}

/// HSV color coordinates used by the interactive color wheel (`hue`, `saturation`, `value` in `0..=1`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsv {
    pub hue: f64,
    pub saturation: f64,
    pub value: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WheelPart {
    Hue,
    Triangle,
}

impl Hsv {
    #[must_use]
    pub fn from_rgb(rgb: RgbColor, previous_hue: f64) -> Self {
        let [r, g, b] = [rgb.r, rgb.g, rgb.b].map(|channel| f64::from(channel) / 255.0);
        let value = r.max(g).max(b);
        let chroma = value - r.min(g).min(b);
        let hue = if chroma == 0.0 {
            previous_hue
        } else {
            let sector = if value == r {
                (g - b) / chroma
            } else if value == g {
                2.0 + (b - r) / chroma
            } else {
                4.0 + (r - g) / chroma
            };
            (sector / 6.0).rem_euclid(1.0)
        };
        Self {
            hue,
            saturation: if value == 0.0 { 0.0 } else { chroma / value },
            value,
        }
    }

    #[must_use]
    pub fn rgb(self) -> RgbColor {
        let channel = |offset: f64| {
            let k = (offset + self.hue * 6.0).rem_euclid(6.0);
            (255.0 * self.value * (1.0 - self.saturation * k.min(4.0 - k).clamp(0.0, 1.0))).round()
                as u8
        };
        RgbColor::new(channel(5.0), channel(3.0), channel(1.0))
    }

    pub(super) fn axes(self) -> [Vec2; 3] {
        [0.0, -1.0 / 3.0, 1.0 / 3.0].map(|offset| {
            let (sin, cos) = ((self.hue + offset) * TAU).sin_cos();
            Vec2::new(sin, -cos)
        })
    }

    fn weights(self, point: Vec2) -> [f64; 3] {
        self.axes()
            .map(|axis| (1.0 + 2.0 * point.dot(axis) / TRIANGLE) / 3.0)
    }

    pub(super) fn marker(self) -> Vec2 {
        let [hue, white, black] = self.axes();
        let chroma = self.value * self.saturation;
        TRIANGLE * (hue * chroma + white * (self.value - chroma) + black * (1.0 - self.value))
    }

    pub(super) fn hit(self, point: Vec2) -> Option<WheelPart> {
        if (RING_INNER..=1.0).contains(&point.hypot()) {
            Some(WheelPart::Hue)
        } else if self.weights(point).iter().all(|weight| *weight >= -1e-6) {
            Some(WheelPart::Triangle)
        } else {
            None
        }
    }

    pub(super) fn pick(mut self, part: WheelPart, point: Vec2) -> Self {
        match part {
            WheelPart::Hue => {
                if point.hypot() > 1e-6 {
                    self.hue = (point.x.atan2(-point.y) / TAU).rem_euclid(1.0);
                }
            }
            WheelPart::Triangle => {
                let mut weights = self.weights(point);
                if weights.iter().any(|weight| *weight < 0.0) {
                    let vertices = self.axes().map(|axis| axis * TRIANGLE);
                    let projected = (0..3)
                        .map(|index| {
                            let start = vertices[index];
                            let edge = vertices[(index + 1) % 3] - start;
                            let factor =
                                ((point - start).dot(edge) / edge.dot(edge)).clamp(0.0, 1.0);
                            start + edge * factor
                        })
                        .min_by(|left, right| {
                            (*left - point).hypot().total_cmp(&(*right - point).hypot())
                        })
                        .expect("a triangle has three edges");
                    weights = self.weights(projected);
                }
                self.value = (weights[0] + weights[1]).clamp(0.0, 1.0);
                if self.value > 1e-6 {
                    self.saturation = (weights[0] / self.value).clamp(0.0, 1.0);
                }
            }
        }
        self
    }
}
