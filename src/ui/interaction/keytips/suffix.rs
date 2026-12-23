use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RenderEffect, RwSignal, Signal, on_cleanup_local};
use zgui::view::ShowProps;
use zgui::vocab::Role;
use zgui::{component, view};

use super::layout::estimated_badge_size;
use super::registry::{DialogScopeId, KeytipRegistry};
use super::{SUFFIX_DURATION_MS, SUFFIX_GAP, install_keytip_stylesheet};
use crate::app::Gds;
use crate::ui::interaction::shortcut::Shortcut;

/// In-flow `140ms` width-animated keytip suffix rendered beside text [`crate::ui::button::Button`] labels.
#[component]
pub fn KeytipSuffix(
    shortcut: Shortcut,
    #[prop(into, default = Signal::stored_local(true))] enabled: Signal<bool, LocalStorage>,
) -> impl IntoView {
    install_keytip_stylesheet();
    let registry = KeytipRegistry::current();
    let my_scope = DialogScopeId::current().map(|s| s.0);
    let last_label: RwSignal<Option<String>, LocalStorage> = RwSignal::new_local(None);

    let active_label = Signal::derive_local({
        let shortcut = shortcut.clone();
        move || {
            let reg = registry?;
            if !enabled.get() || !reg.is_scope_active(my_scope) {
                return None;
            }
            let held = reg.held().get()?;
            shortcut.compact_label(held)
        }
    });

    let cache_fx = RenderEffect::new(move |_| {
        if let Some(label) = active_label.get()
            && last_label.get_untracked().as_deref() != Some(label.as_str())
        {
            last_label.set(Some(label));
        }
    });
    on_cleanup_local(move || drop(cache_fx));

    let target = Signal::derive_local(move || {
        if active_label.get().is_some() {
            1.0
        } else {
            0.0
        }
    });
    let progress = crate::appearance::motion::use_transition(target, SUFFIX_DURATION_MS);

    let inner_ref = NodeRef::new();
    let show = Signal::derive_local(move || {
        (progress.get() > 0.001 || active_label.get().is_some()) && last_label.get().is_some()
    });
    let observed_inner = inner_ref.observe_border_size_while(move || show.get());

    view! {
        Show(when = move || show.get()) {
            box(
                class = "gds-keytip-suffix",
                a11y:hidden = true,
                style:width = move || {
                    let scale = Gds::try_current()
                        .map_or(1.0, |gds| gds.appearance().typography().scaled(1.0));
                    let gap_px = (SUFFIX_GAP * scale).round();
                    let label_text = last_label.get().unwrap_or_default();
                    let fallback_width = estimated_badge_size(&label_text).width.0 + gap_px;
                    let total_width = observed_inner
                        .get()
                        .map(|sz| (sz.width.0 / crate::ui::support::node_scale(&inner_ref)).ceil())
                        .filter(|&w| w > 1.0)
                        .unwrap_or(fallback_width);
                    let p = progress.get();
                    Some(format!("{:.2}px", (total_width * p).max(0.0)))
                },
            ) {
                box(
                    node_ref = inner_ref,
                    class = "gds-keytip-suffix__inner",
                    style:padding-left = move || {
                        let scale = Gds::try_current()
                            .map_or(1.0, |gds| gds.appearance().typography().scaled(1.0));
                        Some(format!("{:.1}px", (SUFFIX_GAP * scale).round()))
                    },
                    style:opacity = move || Some(format!("{:.3}", progress.get().clamp(0.0, 1.0))),
                    a11y:role = Role::Label,
                    a11y:label = move || last_label.get().unwrap_or_default(),
                ) {
                    text(class = "gds-keytip-badge") {{move || last_label.get().unwrap_or_default()}}
                }
            }
        }
    }
}
