//! Determinate and indeterminate linear [`Progress`] and circular [`RingProgress`] indicators.
//!
//! [`Progress`] wraps `zgui_ui::Progress` in GDS semantic tones, sizing tiers, and optional header
//! labels/readouts. [`RingProgress`] uses an analytical GPU SDF coverage shader (mirroring
//! [`crate::ui::Spinner`]) so the circular track and round-capped arc inherit CSS `currentColor`
//! cleanly at every fractional HiDPI scale without initializing vector path rasterization.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::view::{AttrName, current_host};
use zgui::vocab::Role;
use zgui::{component, include_css, view};
use zgui_ui::{ProgressProps as ZuiProgressProps, ProgressStyle};

use crate::ui::primitives::spinner::SpinnerProps;

const ZUI_PROGRESS_SHEET: &str = "zui-progress";
const PROGRESS_SHEET: &str = "gds-ui-progress";
const PROGRESS_CSS: &str = include_css!("progress.css");

#[repr(C)]
#[derive(Clone, Copy, Default, ShaderParams)]
struct RingProgressParams {
    fraction: f32,
    stroke: f32,
}

static RING_PROGRESS_SHADER: ShaderEffect<RingProgressParams> = shader! {
    name: "gds-ring-progress",
    mode: Coverage,
    params: RingProgressParams,
    source: r#"
        const TRACK_ALPHA: f32 = 0.16;
        const TAU: f32 = 6.283185307179586;
        const HALF_PI: f32 = 1.5707963267948966;

        struct Params {
            fraction: f32,
            stroke: f32,
        }

        fn arc_coverage(p: vec2<f32>, ring_r: f32, half_stroke: f32, mid: f32, half_span: f32) -> f32 {
            let c = cos(mid);
            let s = sin(mid);
            let q = vec2<f32>(p.x * c + p.y * s, abs(-p.x * s + p.y * c));
            let sc = vec2<f32>(cos(half_span), sin(half_span));
            let centerline = select(
                length(q - sc * ring_r),
                abs(length(q) - ring_r),
                sc.y * q.x > sc.x * q.y,
            );
            return smoothstep(0.55, -0.55, centerline - half_stroke);
        }

        fn coverage(in: ShaderInput, params: Params) -> f32 {
            let extent = min(in.size.x, in.size.y);
            let half = extent * 0.5;
            if half <= 1.0 {
                return 0.0;
            }
            let scale = max(in.scale, 1.0);
            let stroke_css = clamp(params.stroke, 1.5, 16.0);
            let half_stroke = stroke_css * scale * 0.5;
            let ring_r = max(half - half_stroke - 0.5 * scale, 1.0);
            let p = in.local - in.size * 0.5;

            let ring_cov = smoothstep(0.55, -0.55, abs(length(p) - ring_r) - half_stroke);
            if ring_cov <= 0.0 {
                return 0.0;
            }

            let frac = clamp(params.fraction, 0.0, 1.0);
            if frac <= 0.0005 {
                return ring_cov * TRACK_ALPHA;
            }
            if frac >= 0.9995 {
                return ring_cov;
            }

            let span = frac * TAU;
            let half_span = span * 0.5;
            // Start at 12 o'clock (-PI/2) and sweep clockwise.
            let mid = -HALF_PI + half_span;
            let arc_cov = arc_coverage(p, ring_r, half_stroke, mid, half_span);
            return ring_cov * TRACK_ALPHA + arc_cov * (1.0 - TRACK_ALPHA);
        }
    "#,
};

fn install_progress_stylesheets() {
    let _ = RING_PROGRESS_SHADER.register();
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(ZUI_PROGRESS_SHEET, ProgressStyle::CSS);
        zgui::view::install_stylesheet(PROGRESS_SHEET, PROGRESS_CSS);
    }
}

/// Semantic color tone for [`Progress`] and [`RingProgress`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProgressTone {
    #[default]
    Primary,
    Success,
    Warning,
    Danger,
    Muted,
}

impl ProgressTone {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Danger => "danger",
            Self::Muted => "muted",
        }
    }
}

/// Track thickness tier for linear [`Progress`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProgressSize {
    Xs,
    #[default]
    Sm,
    Md,
}

impl ProgressSize {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Xs => "xs",
            Self::Sm => "sm",
            Self::Md => "md",
        }
    }
}

/// Normalizes a progress reading into a finite `0.0..=1.0` fraction.
#[must_use]
pub fn progress_fraction(value: f64, max: f64) -> f64 {
    if !value.is_finite() || !max.is_finite() || max <= 0.0 {
        return 0.0;
    }
    (value / max).clamp(0.0, 1.0)
}

/// Formats a normalized progress reading as a whole-number percentage (`0%`–`100%`).
#[must_use]
pub fn format_progress_percent(value: Option<f64>, max: f64) -> Option<String> {
    let pct = (progress_fraction(value?, max) * 100.0).round() as u32;
    Some(format!("{pct}%"))
}

/// Linear progress bar supporting determinate (`Some(v)`) and animated indeterminate (`None`) states.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn Progress(
    #[prop(into, default = Signal::stored_local(None))] value: Signal<Option<f64>, LocalStorage>,
    #[prop(default = 100.0)] max: f64,
    #[prop(into, default = Signal::stored_local(ProgressTone::Primary))] tone: Signal<
        ProgressTone,
        LocalStorage,
    >,
    #[prop(default = ProgressSize::Sm)] size: ProgressSize,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(default = false)] show_value: bool,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_progress_stylesheets();
    let has_header = label.is_some() || show_value;
    let a11y_label = label.map(|sig| sig.get_untracked());
    let own = Attrs::new()
        .attribute(AttrName::new("data-tone"), move || {
            Some(tone.get().as_str().to_owned())
        })
        .attribute(AttrName::new("data-size"), Some(size.as_str().to_owned()));

    let bar = AnyView::new(view! {
        ZuiProgress(
            value = value,
            max = max,
            label = a11y_label,
            class = "gds-progress__bar",
            {..own},
        )
    });

    if !has_header {
        return AnyView::new(view! {
            box(class = "gds-progress", class = class, {..attrs}) {
                {bar}
            }
        });
    }

    AnyView::new(view! {
        column(class = "gds-progress", class = class, {..attrs}) {
            row(class = "gds-progress__header") {
                {label.map(|sig| AnyView::new(view! {
                    text(class = "gds-progress__label") {{move || sig.get()}}
                }))}
                {show_value.then(|| AnyView::new(view! {
                    text(class = "gds-progress__value") {
                        {move || format_progress_percent(value.get(), max).unwrap_or_default()}
                    }
                }))}
            }
            {bar}
        }
    })
}

/// Circular progress ring rendered with a single analytical SDF coverage quad.
///
/// Pass `value = Some(v)` for a clockwise determinate arc from 12 o'clock, or `value = None` for
/// an indeterminate orbital [`crate::ui::Spinner`]. Optional `children` render centered inside the ring.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn RingProgress(
    #[prop(into, default = Signal::stored_local(None))] value: Signal<Option<f64>, LocalStorage>,
    #[prop(default = 100.0)] max: f64,
    #[prop(default = 48.0)] size: f32,
    #[prop(default = 4.0)] stroke_width: f32,
    #[prop(into, default = Signal::stored_local(ProgressTone::Primary))] tone: Signal<
        ProgressTone,
        LocalStorage,
    >,
    #[prop(into, optional)] label: Option<Signal<String, LocalStorage>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    install_progress_stylesheets();
    let clamped_size = size.max(16.0);
    let clamped_stroke = stroke_width.clamp(1.5, (clamped_size * 0.35).max(1.5));
    let size_px = format!("{clamped_size}px");
    let stroke_str = format!("{clamped_stroke:.3}");

    let mut semantics = A11yBinding::new(Role::ProgressIndicator)
        .step(move |a11y| match value.get() {
            Some(v) => a11y.numeric_value(v.clamp(0.0, max.max(0.0))),
            None => a11y.busy(true),
        })
        .step(move |a11y| a11y.numeric_range(0.0, max.max(0.0)));
    if let Some(lbl) = label {
        semantics = semantics.label(move || lbl.get());
    }

    let own = Attrs::new()
        .attribute(AttrName::new("data-tone"), move || {
            Some(tone.get().as_str().to_owned())
        })
        .attribute(AttrName::new("data-state"), move || {
            Some(if value.get().is_some() {
                "determinate".to_owned()
            } else {
                "indeterminate".to_owned()
            })
        })
        .a11y_from(semantics);

    let center_slot = children.map(|inner| {
        AnyView::new(view! {
            box(class = "gds-ring-progress__center") {
                {inner.into_view_once()}
            }
        })
    });

    view! {
        box(
            class = "gds-ring-progress",
            var:--gds-ring-size = size_px,
            {..own},
            class = class,
            {..attrs},
        ) {
            {move || {
                if let Some(current) = value.get() {
                    let frac = format!("{:.5}", progress_fraction(current, max));
                    let stroke_val = stroke_str.clone();
                    AnyView::new(view! {
                        box(
                            class = "gds-ring-progress__arc",
                            var:--gds-ring-progress-fraction = frac,
                            var:--gds-ring-progress-stroke = stroke_val,
                            a11y:hidden = true,
                        )
                    })
                } else {
                    AnyView::new(view! {
                        Spinner(size = clamped_size)
                    })
                }
            }}
            {center_slot}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{format_progress_percent, progress_fraction};

    #[test]
    fn progress_fraction_clamps_bounds_and_invalid_inputs() {
        assert!((progress_fraction(25.0, 100.0) - 0.25).abs() < 1e-9);
        assert!((progress_fraction(-10.0, 100.0) - 0.0).abs() < 1e-9);
        assert!((progress_fraction(240.0, 100.0) - 1.0).abs() < 1e-9);
        assert!((progress_fraction(50.0, 0.0) - 0.0).abs() < 1e-9);
        assert!((progress_fraction(f64::NAN, 100.0) - 0.0).abs() < 1e-9);
        assert!((progress_fraction(1.0, f64::INFINITY) - 0.0).abs() < 1e-9);
    }

    #[test]
    fn percent_formatting_handles_determinate_and_indeterminate() {
        assert_eq!(format_progress_percent(None, 100.0), None);
        assert_eq!(
            format_progress_percent(Some(0.0), 100.0).as_deref(),
            Some("0%")
        );
        assert_eq!(
            format_progress_percent(Some(66.6), 100.0).as_deref(),
            Some("67%")
        );
        assert_eq!(
            format_progress_percent(Some(3.0), 4.0).as_deref(),
            Some("75%")
        );
        assert_eq!(
            format_progress_percent(Some(150.0), 100.0).as_deref(),
            Some("100%")
        );
    }
}
