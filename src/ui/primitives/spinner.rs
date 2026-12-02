//! Shared indeterminate loading spinner rendered via an analytical SDF coverage shader.
//!
//! Uses a single GPU coverage quad (`--zgui-shape`) paired with a placement-only CSS orbital
//! rotation so it never initializes the path rasteriser, stays crisp at every size and DPI scale,
//! inherits `currentColor`, and stops requesting frames immediately under reduced motion or when
//! hidden with `display: none`.

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal};
use zgui::shader::NoParams;
use zgui::view::{AttrName, current_host};
use zgui::vocab::Role;
use zgui::{component, css, view};

use crate::app::Gds;

const SPINNER_SHEET: &str = "gds-ui-spinner";

/// Animated precision breathing arc over a subtle concentric track.
///
/// The CSS `transform: rotate(...)` animation drives continuous clockwise orbital rotation and
/// frame invalidation without touching style cascade or layout, while `in.time` modulates an
/// overlapping cubic-bezier head/tail sweep that advances 270 degrees per cycle (4-cycle symmetry)
/// with C1-continuous velocity across loop boundaries.
static SPINNER_SHADER: ShaderEffect<NoParams> = shader! {
    name: "gds-spinner",
    mode: Coverage,
    reads: [Time],
    source: r#"
        const CYCLE_SEC: f32 = 1.45;
        const PHASE_OFFSET: f32 = 0.25;
        const CYCLE_STEP: f32 = 4.71238898038469; // 1.5 * pi (270 deg)
        const MIN_SPAN: f32 = 0.9424777960769379; // 0.30 * pi (54 deg)
        const OVERLAP_SPAN: f32 = 0.62;
        const TAIL_DELAY: f32 = 0.38;
        const TRACK_ALPHA: f32 = 0.14;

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

        fn arc_coverage(p: vec2<f32>, ring_r: f32, half_stroke: f32, mid: f32, half_span: f32) -> f32 {
            let c = cos(mid);
            let s = sin(mid);
            // Rotate p by -mid so the arc midpoint points along +X, then fold across X.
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
            let css_size = extent / scale;
            let stroke_css = clamp(css_size * 0.08 + 0.45, 1.45, 2.75);
            let half_stroke = stroke_css * scale * 0.5;
            let outer_r = half * 0.875;
            let ring_r = max(outer_r - half_stroke, 1.0);
            let p = in.local - in.size * 0.5;

            let ring_cov = smoothstep(0.55, -0.55, abs(length(p) - ring_r) - half_stroke);
            if ring_cov <= 0.0 {
                return 0.0;
            }

            let raw_cycles = max(in.time, 0.0) / CYCLE_SEC + PHASE_OFFSET;
            let cycle = floor(raw_cycles);
            let u = raw_cycles - cycle;
            let cycle_mod4 = cycle - 4.0 * floor(cycle * 0.25);
            let base = cycle_mod4 * CYCLE_STEP - 1.5707963267948966;

            let head_p = ease_standard(u / OVERLAP_SPAN);
            let tail_p = ease_standard((u - TAIL_DELAY) / OVERLAP_SPAN);
            let tail = base + tail_p * CYCLE_STEP;
            let head = base + MIN_SPAN + head_p * CYCLE_STEP;
            let mid = 0.5 * (tail + head);
            let half_span = clamp(0.5 * (head - tail), 0.05, 3.12);

            let arc_cov = arc_coverage(p, ring_r, half_stroke, mid, half_span);
            // Because arc_cov <= ring_cov everywhere, this preserves exact radial anti-aliasing
            // along the active arc while smoothly transitioning the round endcaps into the track.
            return ring_cov * TRACK_ALPHA + arc_cov * (1.0 - TRACK_ALPHA);
        }
    "#,
};

/// Static reduced-motion counterpart: a poised 260-degree round-capped arc over the same track,
/// leaving a clean top-right gap without scheduling animation frames.
static SPINNER_STATIC_SHADER: ShaderEffect<NoParams> = shader! {
    name: "gds-spinner-static",
    mode: Coverage,
    source: r#"
        const STATIC_MID: f32 = 2.356194490192345; // 135 deg (bottom-left, gap at top-right)
        const STATIC_HALF_SPAN: f32 = 2.2689280275926285; // 130 deg (260 deg arc)
        const TRACK_ALPHA: f32 = 0.14;

        fn coverage(in: ShaderInput, params: Params) -> f32 {
            let extent = min(in.size.x, in.size.y);
            let half = extent * 0.5;
            if half <= 1.0 {
                return 0.0;
            }
            let scale = max(in.scale, 1.0);
            let css_size = extent / scale;
            let stroke_css = clamp(css_size * 0.08 + 0.45, 1.45, 2.75);
            let half_stroke = stroke_css * scale * 0.5;
            let outer_r = half * 0.875;
            let ring_r = max(outer_r - half_stroke, 1.0);
            let p = in.local - in.size * 0.5;

            let ring_cov = smoothstep(0.55, -0.55, abs(length(p) - ring_r) - half_stroke);
            if ring_cov <= 0.0 {
                return 0.0;
            }

            let c = cos(STATIC_MID);
            let s = sin(STATIC_MID);
            let q = vec2<f32>(p.x * c + p.y * s, abs(-p.x * s + p.y * c));
            let sc = vec2<f32>(cos(STATIC_HALF_SPAN), sin(STATIC_HALF_SPAN));
            let centerline = select(
                length(q - sc * ring_r),
                abs(length(q) - ring_r),
                sc.y * q.x > sc.x * q.y,
            );
            let arc_cov = smoothstep(0.55, -0.55, centerline - half_stroke);
            return ring_cov * TRACK_ALPHA + arc_cov * (1.0 - TRACK_ALPHA);
        }
    "#,
};

const SPINNER_CSS: &str = css!(
    r#"
    .gds-spinner {
        display: inline-block;
        flex-shrink: 0;
        width: var(--gds-spinner-size, 16px);
        height: var(--gds-spinner-size, 16px);
        border-radius: 9999px;
        background-color: currentColor;
        --zgui-shape: gds-spinner;
        transform: rotate(0deg);
        animation: gds-spinner-orbit 2200ms linear infinite;
    }

    .gds-spinner[data-reduced-motion="true"] {
        --zgui-shape: gds-spinner-static;
        animation: none;
        transform: none;
    }

    @keyframes gds-spinner-orbit {
        0% { transform: rotate(0deg); }
        100% { transform: rotate(360deg); }
    }
    "#
);

fn install_spinner_stylesheets() {
    let _ = SPINNER_SHADER.register();
    let _ = SPINNER_STATIC_SHADER.register();
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(SPINNER_SHEET, SPINNER_CSS);
    }
}

/// Renders an indeterminate monochrome loading indicator whose arc and subtle track inherit CSS
/// `color`.
///
/// Mirrors [`crate::ui::Icon`] sizing and accessibility conventions: pass `label` for standalone
/// status indicators (`Role::Status`, `busy = true`), or omit `label` inside busy controls and
/// labelled rows so assistive technology avoids duplicate status nodes.
#[component]
pub fn Spinner(
    /// Square spinner side length in logical CSS pixels.
    #[prop(default = crate::appearance::tokens::ICON_SIZE)]
    size: f32,
    /// Optional accessible status name; hidden from assistive technologies when omitted.
    #[prop(into, optional)]
    label: Option<Signal<String, LocalStorage>>,
    /// Optional reference to the underlying `<box>` node.
    #[prop(optional)]
    node_ref: Option<NodeRef>,
    /// Extra CSS classes appended after `.gds-spinner`.
    #[prop(into, optional)]
    class: Classes,
    /// Forwarded element attributes, event listeners, and accessibility bindings.
    #[prop(attrs)]
    attrs: Attrs,
) -> impl IntoView {
    install_spinner_stylesheets();

    let semantics = match label {
        Some(text) => A11yBinding::new(Role::Status)
            .label(move || text.get())
            .busy(true),
        None => A11yBinding::new(Role::Image).hidden(true),
    };
    let own = Attrs::new()
        .attribute(AttrName::new("data-reduced-motion"), move || {
            Gds::try_current()
                .is_some_and(|gds| gds.appearance().motion().reduced())
                .then(|| "true".to_owned())
        })
        .a11y_from(semantics);
    let size_px = format!("{size}px");

    view! {
        box(
            class = "gds-spinner",
            node_ref = node_ref.unwrap_or_default(),
            var:--gds-spinner-size = size_px,
            {..own},
            {..attrs},
            class = class
        )
    }
}

#[cfg(test)]
mod tests;
