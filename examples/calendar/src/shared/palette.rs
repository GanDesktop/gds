//! Calendar colors are data, not theme: clamp OKLCH lightness at render time (Light L<=0.62,
//! Dark L>=0.72) over `--gds-foreground` text without rewriting disk `color` files.
//!
//! Operates on primitive `(u8, u8, u8)` channels so `shared` remains free of `entities`.

use gds::{app::Gds, appearance::theme::Mode};

const LIGHT_MAX_OKLCH_L: f64 = 0.62;
const DARK_MIN_OKLCH_L: f64 = 0.72;

fn current_is_dark() -> bool {
    Gds::try_current()
        .map(|gds| gds.appearance().theme().mode() == Mode::Dark)
        .unwrap_or(true)
}

fn srgb_u8_to_linear(channel: u8) -> f64 {
    let c = f64::from(channel) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb_u8(linear: f64) -> u8 {
    let clamped = linear.clamp(0.0, 1.0);
    let encoded = if clamped <= 0.003_130_8 {
        12.92 * clamped
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Converts 8-bit sRGB into Björn Ottosson's OKLab `(L, a, b)`.
fn srgb_to_oklab(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let lr = srgb_u8_to_linear(r);
    let lg = srgb_u8_to_linear(g);
    let lb = srgb_u8_to_linear(b);

    let l = 0.412_221_470_8 * lr + 0.536_332_536_3 * lg + 0.051_445_992_9 * lb;
    let m = 0.211_903_498_2 * lr + 0.680_699_545_1 * lg + 0.107_396_956_6 * lb;
    let s = 0.088_302_461_9 * lr + 0.281_718_837_6 * lg + 0.629_978_700_5 * lb;

    let l_ = l.cbrt();
    let m_ = m.cbrt();
    let s_ = s.cbrt();

    let ok_l = 0.210_454_255_3 * l_ + 0.793_617_785_0 * m_ - 0.004_072_046_8 * s_;
    let ok_a = 1.977_998_495_1 * l_ - 2.428_592_205_0 * m_ + 0.450_593_709_9 * s_;
    let ok_b = 0.025_904_037_1 * l_ + 0.782_771_766_2 * m_ - 0.808_675_766_0 * s_;
    (ok_l, ok_a, ok_b)
}

/// Converts OKLab `(L, a, b)` back to linear sRGB `(r, g, b)` (may exceed `[0, 1]` out of gamut).
fn oklab_to_linear_srgb(ok_l: f64, ok_a: f64, ok_b: f64) -> (f64, f64, f64) {
    let l_ = ok_l + 0.396_337_777_4 * ok_a + 0.215_803_757_3 * ok_b;
    let m_ = ok_l - 0.105_561_345_8 * ok_a - 0.063_854_172_8 * ok_b;
    let s_ = ok_l - 0.089_484_177_5 * ok_a - 1.291_485_548_0 * ok_b;

    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;

    let lr = 4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s;
    let lg = -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s;
    let lb = -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s;
    (lr, lg, lb)
}

fn in_srgb_gamut(r: f64, g: f64, b: f64) -> bool {
    const EPS: f64 = 1e-6;
    (-EPS..=1.0 + EPS).contains(&r)
        && (-EPS..=1.0 + EPS).contains(&g)
        && (-EPS..=1.0 + EPS).contains(&b)
}

/// Returns the OKLCH lightness `L ∈ [0.0, 1.0]` of an 8-bit sRGB color.
#[cfg(test)]
pub fn oklch_lightness(r: u8, g: u8, b: u8) -> f64 {
    srgb_to_oklab(r, g, b).0
}

/// Clamps an arbitrary `#RRGGBB` calendar color in OKLCH lightness for render-time legibility
/// (Light `L <= 0.62`, Dark `L >= 0.72`) while preserving hue and gamut-safe chroma.
#[must_use]
pub fn clamp_oklch_lightness(r: u8, g: u8, b: u8, is_dark: bool) -> (u8, u8, u8) {
    let (l, a, ok_b) = srgb_to_oklab(r, g, b);
    let target_l = if is_dark {
        l.max(DARK_MIN_OKLCH_L)
    } else {
        l.min(LIGHT_MAX_OKLCH_L)
    };
    if (target_l - l).abs() < 1e-9 {
        return (r, g, b);
    }

    let (mut lr, mut lg, mut lb) = oklab_to_linear_srgb(target_l, a, ok_b);
    if !in_srgb_gamut(lr, lg, lb) {
        // Bisect chroma scale along constant (target_l, hue) to fit inside sRGB without hue shift.
        let mut lo = 0.0_f64;
        let mut hi = 1.0_f64;
        for _ in 0..20 {
            let mid = 0.5 * (lo + hi);
            let (tr, tg, tb) = oklab_to_linear_srgb(target_l, a * mid, ok_b * mid);
            if in_srgb_gamut(tr, tg, tb) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (lr, lg, lb) = oklab_to_linear_srgb(target_l, a * lo, ok_b * lo);
    }

    (
        linear_to_srgb_u8(lr),
        linear_to_srgb_u8(lg),
        linear_to_srgb_u8(lb),
    )
}

pub fn rgb_hex(r: u8, g: u8, b: u8) -> String {
    let (r, g, b) = clamp_oklch_lightness(r, g, b, current_is_dark());
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// Returns a calm, contrast-safe translucent surface fill for event blocks & multi-day bars.
/// Light mode uses 15% tint; Dark mode uses 22% tint; selected boosts gently for clear state.
pub fn rgb_block_fill(r: u8, g: u8, b: u8, selected: bool, tentative: bool) -> String {
    let is_dark = current_is_dark();
    let (r, g, b) = clamp_oklch_lightness(r, g, b, is_dark);
    let alpha = match (is_dark, selected, tentative) {
        (true, true, _) => 0.34,
        (true, false, true) => 0.13,
        (true, false, false) => 0.22,
        (false, true, _) => 0.26,
        (false, false, true) => 0.09,
        (false, false, false) => 0.15,
    };
    format!("rgba({r}, {g}, {b}, {alpha:.2})")
}

pub fn rgb_border(r: u8, g: u8, b: u8, selected: bool) -> String {
    let is_dark = current_is_dark();
    let (r, g, b) = clamp_oklch_lightness(r, g, b, is_dark);
    if selected {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("rgba({r}, {g}, {b}, 0.42)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_extreme_light_and_dark_colors_in_oklch_while_preserving_hue() {
        // Very pale yellow (#FFFFEE) in Light mode must darken to OKLCH L <= 0.62 while staying warm.
        assert!(oklch_lightness(0xFF, 0xFF, 0xEE) > 0.95);
        let (lr, lg, lb) = clamp_oklch_lightness(0xFF, 0xFF, 0xEE, false);
        assert!(
            oklch_lightness(lr, lg, lb) <= LIGHT_MAX_OKLCH_L + 0.01,
            "light mode clamped L={:.3} exceeded {LIGHT_MAX_OKLCH_L}",
            oklch_lightness(lr, lg, lb)
        );
        assert!(lr > lb && lg > lb, "warm yellow hue must be preserved");

        // Near-black navy (#080C18) in Dark mode must lighten to OKLCH L >= 0.72 while staying cool blue.
        assert!(oklch_lightness(0x08, 0x0C, 0x18) < 0.20);
        let (dr, dg, db) = clamp_oklch_lightness(0x08, 0x0C, 0x18, true);
        assert!(
            oklch_lightness(dr, dg, db) >= DARK_MIN_OKLCH_L - 0.01,
            "dark mode clamped L={:.3} fell below {DARK_MIN_OKLCH_L}",
            oklch_lightness(dr, dg, db)
        );
        assert!(db > dr, "cool blue hue must be preserved");

        // Already-calibrated colors remain untouched.
        assert_eq!(
            clamp_oklch_lightness(0x2F, 0x6F, 0xA8, false),
            (0x2F, 0x6F, 0xA8)
        );
        assert_eq!(
            clamp_oklch_lightness(0x8E, 0xC2, 0xF0, true),
            (0x8E, 0xC2, 0xF0)
        );
    }
}
