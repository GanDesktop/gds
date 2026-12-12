//! Shared capacity meter: the filled part is occupied or reserved; the
//! remaining track is available. Callers supply a localized byte summary.

use zgui::prelude::*;
use zgui::reactive::LocalStorage;
use zgui::shader::NoParams;
use zgui::view::{AttrName, current_host};
use zgui::vocab::Role;
use zgui::{component, include_css, view};

use crate::app::Gds;

/// Semantic fill emphasis for [`CapacityBar`].
///
/// `Auto` colors fills at `>= 85%` as warning (`--gds-warning`) and `>= 95%` as danger
/// (`--gds-error`); `Normal` keeps the default `--gds-primary` fill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CapacityTone {
    #[default]
    Normal,
    Auto,
    Warning,
    Danger,
}

impl CapacityTone {
    const WARNING_THRESHOLD: f32 = 0.85;
    const DANGER_THRESHOLD: f32 = 0.95;

    fn resolve(self, used: Option<f32>) -> Option<&'static str> {
        match self {
            Self::Normal => None,
            Self::Warning => Some("warning"),
            Self::Danger => Some("danger"),
            Self::Auto => match used {
                Some(v) if v >= Self::DANGER_THRESHOLD => Some("danger"),
                Some(v) if v >= Self::WARNING_THRESHOLD => Some("warning"),
                _ => None,
            },
        }
    }
}

const CAPACITY_SHEET: &str = "gds-ui-capacity";

/// Animated dual-wave elastic linear loading bar matching [`crate::ui::Spinner`]'s analytical SDF
/// coverage architecture.
///
/// Renders two staggered, round-capped capsules sweeping smoothly left-to-right inside the `4px`
/// rounded track without squishing endcaps under CSS `scaleX` or triggering the path rasteriser.
static CAPACITY_INDETERMINATE_SHADER: ShaderEffect<NoParams> = shader! {
    name: "gds-capacity-indeterminate",
    mode: Coverage,
    reads: [Time],
    source: r#"
        const CYCLE_SEC: f32 = 1.65;
        const PHASE_OFFSET: f32 = 0.22;

        // Exact cubic-bezier(0.4, 0.0, 0.2, 1.0) matching --gds-motion-ease-standard.
        fn ease_standard(x: f32) -> f32 {
            let cx = clamp(x, 0.0, 1.0);
            var t = cx;
            for (var i = 0; i < 5; i = i + 1) {
                let xt = ((1.6 * t - 1.8) * t + 1.2) * t;
                let dx = (4.8 * t - 3.6) * t + 1.2;
                t = clamp(t - (xt - cx) / max(dx, 1.0e-4), 0.0, 1.0);
            }
            return t * t * (3.0 - 2.0 * t);
        }

        // Exact horizontal rounded capsule coverage in device pixels.
        fn pill_cov(p: vec2<f32>, x0: f32, x1: f32, half_h: f32) -> f32 {
            if x1 <= x0 {
                return 0.0;
            }
            let r = min(half_h, 0.5 * (x1 - x0));
            let cx = clamp(p.x, x0 + r, x1 - r);
            let d = length(vec2<f32>(p.x - cx, p.y - half_h)) - r;
            return smoothstep(0.55, -0.55, d);
        }

        fn wave_cov(p: vec2<f32>, width: f32, half_h: f32, progress: f32, head_window: f32, tail_delay: f32) -> f32 {
            if progress <= 0.0 || progress >= 1.0 {
                return 0.0;
            }
            let head = ease_standard(progress / head_window);
            let tail = ease_standard((progress - tail_delay) / (1.0 - tail_delay));
            let x0 = (-0.06 + 1.12 * tail) * width;
            let x1 = (-0.06 + 1.12 * head) * width;
            return pill_cov(p, x0, x1, half_h);
        }

        fn coverage(in: ShaderInput, params: Params) -> f32 {
            let width = in.size.x;
            let height = in.size.y;
            if width <= 1.0 || height <= 0.5 {
                return 0.0;
            }
            let half_h = height * 0.5;
            let track_cov = pill_cov(in.local, 0.0, width, half_h);
            if track_cov <= 0.0 {
                return 0.0;
            }

            let raw = max(in.time, 0.0) / CYCLE_SEC + PHASE_OFFSET;
            let u = raw - floor(raw);
            let u2_raw = u + 0.46;
            let u2 = u2_raw - floor(u2_raw);

            // Primary sweeping wave (~55% peak) paired with a wrap-around echo wave (~42% peak)
            // so the track stays rhythmically alive with zero dead pauses across loop boundaries.
            let p1 = clamp(u / 0.68, 0.0, 1.0);
            let p2 = clamp(u2 / 0.56, 0.0, 1.0);
            let w1 = wave_cov(in.local, width, half_h, p1, 0.68, 0.24);
            let w2 = wave_cov(in.local, width, half_h, p2, 0.72, 0.20);

            return min(track_cov, max(w1, w2));
        }
    "#,
};

/// Reduced-motion indeterminate counterpart: a calm centered muted pill (`36%` width at `46%`
/// coverage) so it reads unmistakably as measuring rather than a left-anchored usage percentage.
static CAPACITY_STATIC_SHADER: ShaderEffect<NoParams> = shader! {
    name: "gds-capacity-indeterminate-static",
    mode: Coverage,
    source: r#"
        const STATIC_ALPHA: f32 = 0.46;

        fn pill_cov(p: vec2<f32>, x0: f32, x1: f32, half_h: f32) -> f32 {
            if x1 <= x0 {
                return 0.0;
            }
            let r = min(half_h, 0.5 * (x1 - x0));
            let cx = clamp(p.x, x0 + r, x1 - r);
            let d = length(vec2<f32>(p.x - cx, p.y - half_h)) - r;
            return smoothstep(0.55, -0.55, d);
        }

        fn coverage(in: ShaderInput, params: Params) -> f32 {
            let width = in.size.x;
            let height = in.size.y;
            if width <= 1.0 || height <= 0.5 {
                return 0.0;
            }
            let half_h = height * 0.5;
            let x0 = width * 0.32;
            let x1 = width * 0.68;
            return pill_cov(in.local, x0, x1, half_h) * STATIC_ALPHA;
        }
    "#,
};

const CAPACITY_CSS: &str = include_css!("capacity.css");

fn install_capacity_stylesheets() {
    let _ = CAPACITY_INDETERMINATE_SHADER.register();
    let _ = CAPACITY_STATIC_SHADER.register();
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(CAPACITY_SHEET, CAPACITY_CSS);
    }
}

fn normalized_fraction(fraction: Option<f32>, unavailable: bool) -> Option<f32> {
    if unavailable {
        return None;
    }
    fraction
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(0.0, 1.0))
}

fn compact_percent_text(fraction: Option<f32>, unavailable: bool) -> String {
    let Some(used) = normalized_fraction(fraction, unavailable) else {
        return "\u{2014}".to_owned();
    };
    let free = ((1.0 - used).clamp(0.0, 1.0) * 100.0).round();
    format!("{free:.0}%")
}

/// Displays a `4px` borderless capacity bar above a localized byte summary or compact `%` label.
#[allow(clippy::too_many_arguments)]
#[component]
pub fn CapacityBar(
    #[prop(into)] label: Signal<String, LocalStorage>,
    #[prop(into, default = Signal::stored_local(None))] fraction: Signal<Option<f32>, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] compact: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] embedded: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] unavailable: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(false))] selected: Signal<bool, LocalStorage>,
    #[prop(into, default = Signal::stored_local(CapacityTone::Normal))] tone: Signal<
        CapacityTone,
        LocalStorage,
    >,
    #[prop(optional)] node_ref: Option<NodeRef>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_capacity_stylesheets();

    let meter_a11y = A11yBinding::new(Role::ProgressIndicator)
        .label(move || label.get())
        .step(move |a11y| {
            if let Some(used) = normalized_fraction(fraction.get(), unavailable.get()) {
                a11y.numeric_range(0.0, 1.0).numeric_value(f64::from(used))
            } else {
                a11y
            }
        });

    let own = Attrs::new()
        .attribute(AttrName::new("data-compact"), move || {
            compact.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-embedded"), move || {
            embedded.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-unavailable"), move || {
            unavailable.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-loading"), move || {
            (!unavailable.get() && normalized_fraction(fraction.get(), false).is_none())
                .then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-reduced-motion"), move || {
            Gds::try_current()
                .is_some_and(|gds| gds.appearance().motion().reduced())
                .then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-selected"), move || {
            selected.get().then(|| "true".to_owned())
        })
        .attribute(AttrName::new("data-tone"), move || {
            let used = normalized_fraction(fraction.get(), unavailable.get());
            tone.get().resolve(used).map(str::to_owned)
        })
        .a11y_from(meter_a11y);

    view! {
        column(
            class = "gds-capacity",
            node_ref = node_ref.unwrap_or_default(),
            {..own},
            class = class,
            {..attrs}
        ) {
            box(class = "gds-capacity__track") {
                box(
                    class = "gds-capacity__fill",
                    var:--gds-capacity-width = move || {
                        let pct = normalized_fraction(fraction.get(), unavailable.get())
                            .map_or(0.0, |v| v * 100.0);
                        Some(format!("{pct:.2}%"))
                    }
                )
                box(class = "gds-capacity__indeterminate", a11y:hidden = true)
            }
            text(class = "gds-capacity__label") {{move || {
                if compact.get() {
                    compact_percent_text(fraction.get(), unavailable.get())
                } else {
                    label.get()
                }
            }}}
        }
    }
}

#[cfg(test)]
mod tests;
