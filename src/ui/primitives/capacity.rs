//! Shared capacity meter: the filled part is occupied or reserved; the
//! remaining track is available. Callers supply a localized byte summary.

use zgui::prelude::*;
use zgui::reactive::LocalStorage;
use zgui::view::AttrName;
use zgui::vocab::Role;
use zgui::{component, css, view};

use crate::app::Gds;

pub const EXTRA_ROW_HEIGHT: f32 = 32.;

const CAPACITY_SHEET: &str = "gds-ui-capacity";

const CAPACITY_CSS: &str = css!(
    ".gds-capacity.gds-capacity {
        display: flex;
        flex-direction: column;
        align-items: stretch;
        gap: 5px;
        width: 100%;
        min-width: 0px;
        padding-bottom: 6px;
    }
    .gds-capacity.gds-capacity[data-embedded=\"true\"] {
        padding-bottom: 0px;
    }
    .gds-capacity.gds-capacity[data-compact=\"true\"] {
        width: 100%;
        min-width: 0px;
        align-items: stretch;
    }
    .gds-capacity.gds-capacity .gds-capacity__track {
        width: 100%;
        height: 4px;
        border-radius: 2px;
        border: none;
        background: color-mix(in srgb, var(--gds-foreground) 12%, transparent);
        overflow: hidden;
    }
    .gds-capacity.gds-capacity[data-selected=\"true\"] .gds-capacity__track {
        background: color-mix(in srgb, var(--gds-selection-foreground) 18%, transparent);
    }
    .gds-capacity.gds-capacity[data-unavailable=\"true\"] .gds-capacity__track {
        background: color-mix(in srgb, var(--gds-foreground) 10%, transparent);
    }
    .gds-capacity.gds-capacity .gds-capacity__fill {
        height: 100%;
        width: var(--gds-capacity-width, 0%);
        border-radius: 2px;
        background: var(--gds-primary);
        transform: translateX(0);
        transition: width var(--gds-motion-normal, 160ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1));
    }
    .gds-capacity.gds-capacity[data-selected=\"true\"] .gds-capacity__fill {
        background: var(--gds-primary);
    }
    .gds-capacity.gds-capacity[data-unavailable=\"true\"] .gds-capacity__fill {
        width: 0%;
        opacity: 0;
    }
    .gds-capacity.gds-capacity[data-loading=\"true\"] .gds-capacity__fill {
        width: 40%;
        animation: gds-capacity-indeterminate calc(1200ms * (1 - var(--gds-motion-reduced, 0))) var(--gds-motion-ease-standard, ease) infinite;
    }
    .gds-capacity.gds-capacity[data-loading=\"true\"][data-reduced-motion=\"true\"] .gds-capacity__fill {
        animation: none;
        transform: translateX(0);
    }
    @keyframes gds-capacity-indeterminate {
        0% { transform: translateX(-100%); }
        100% { transform: translateX(250%); }
    }
    .gds-capacity.gds-capacity .gds-capacity__label {
        height: 17px;
        line-height: 17px;
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .gds-capacity.gds-capacity[data-selected=\"true\"] .gds-capacity__label {
        color: var(--gds-selection-foreground);
    }
    .gds-capacity.gds-capacity[data-compact=\"true\"] .gds-capacity__label {
        display: flex;
        flex-direction: row;
        justify-content: center;
        align-items: center;
        font-size: var(--gds-text-2xs, 10px);
        font-variant-numeric: tabular-nums;
        text-align: center;
    }"
);

fn install_capacity_stylesheets() {
    crate::ui::styles::install_ui_stylesheets();
    zgui::view::install_stylesheet(CAPACITY_SHEET, CAPACITY_CSS);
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
