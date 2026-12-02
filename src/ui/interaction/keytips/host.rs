use std::collections::HashMap;

use zgui::geom::{CssPx, Point, Rect, Size};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RenderEffect, RwSignal, Signal, on_cleanup_local};
use zgui::view::{OverlayLayer, PortalProps, ShowProps, current_host, events};
use zgui::vocab::Role;
use zgui::{component, view};

use super::install_keytip_stylesheet;
use super::layout::{LabelSlot, candidates, estimated_badge_size, place_labels, rects_intersect};
use super::registry::{
    KeytipRegistry, KeytipWindow, StagedHint, active_occlusion_surface, held_after_key_down,
    held_after_key_up, scope_allows,
};
use crate::ui::interaction::shortcut::HeldModifier;
use crate::ui::support::{attach_window_root_listeners, node_css_bounds};

const POSITION_EPSILON: f32 = 0.05;

#[derive(Clone)]
struct VisibleKeytip {
    id: u64,
    badge_ref: NodeRef,
    label: String,
}

fn render_positioned_keytip(
    item: VisibleKeytip,
    positions: RwSignal<HashMap<u64, (f32, f32)>, LocalStorage>,
) -> AnyView {
    let id = item.id;
    let aria = item.label.clone();
    AnyView::new(view! {
        box(
            node_ref = item.badge_ref,
            class = "gds-keytip-floating",
            style:left = move || {
                positions.with(|map| map.get(&id).map(|(x, _)| format!("{:.1}px", x.round())))
            },
            style:top = move || {
                positions.with(|map| map.get(&id).map(|(_, y)| format!("{:.1}px", y.round())))
            },
            a11y:role = Role::Label,
            a11y:label = aria,
        ) {
            text(class = "gds-keytip-badge") {{item.label}}
        }
    })
}

fn sample_keytips(
    window: KeytipWindow,
    host_ref: NodeRef,
    held_mod: HeldModifier,
    active_modals: &[u64],
    staged: &[StagedHint],
    tracked: bool,
) -> (Vec<VisibleKeytip>, HashMap<u64, (f32, f32)>) {
    if tracked {
        let _ = host_ref.get();
    }
    let window_root = host_ref.window_root();
    let toast_occlusion =
        active_occlusion_surface(window, window_root.and_then(|r| r.get_untracked()), tracked);
    let content = window_root
        .and_then(|root| node_css_bounds(&root))
        .unwrap_or_else(|| {
            Rect::new(
                Point::new(CssPx(0.0), CssPx(0.0)),
                Size::new(CssPx(1280.0), CssPx(800.0)),
            )
        });

    let mut candidates_list = Vec::new();
    for entry in staged {
        if !scope_allows(active_modals, entry.dialog_scope) {
            continue;
        }
        let is_enabled = if tracked {
            entry.enabled.try_get().unwrap_or(false)
        } else {
            entry.enabled.try_get_untracked().unwrap_or(false)
        };
        if !is_enabled {
            continue;
        }
        let Some(label) = entry.shortcut.compact_label(held_mod) else {
            continue;
        };
        if tracked {
            let _ = entry.observed_target.try_get();
            let _ = entry.observed_badge.try_get();
        }
        let Some(anchor) = node_css_bounds(&entry.target) else {
            continue;
        };
        if anchor.size.width.0 <= 0.0
            || anchor.size.height.0 <= 0.0
            || !rects_intersect(anchor, content)
        {
            continue;
        }

        let badge_size = node_css_bounds(&entry.badge_ref)
            .map(|b| Size::new(CssPx(b.size.width.0.ceil()), CssPx(b.size.height.0.ceil())))
            .filter(|sz| sz.width.0 > 1.0 && sz.height.0 > 1.0)
            .unwrap_or_else(|| estimated_badge_size(&label));

        let Some(placement) = (if tracked {
            entry.placement.try_get()
        } else {
            entry.placement.try_get_untracked()
        }) else {
            continue;
        };
        if let Some((toast_ref, toast_rect)) = toast_occlusion {
            let is_toast_hint = entry.target == toast_ref
                || entry
                    .target
                    .get_untracked()
                    .is_some_and(|id| toast_ref.contains(id));
            if !is_toast_hint {
                let control_occluded = anchor.size.width.0 <= toast_rect.size.width.0
                    && anchor.size.height.0 <= toast_rect.size.height.0
                    && rects_intersect(anchor, toast_rect);
                let slot = LabelSlot {
                    anchor,
                    size: badge_size,
                    placement,
                };
                let badge_occluded = candidates(slot, content).first().is_some_and(|origin| {
                    rects_intersect(Rect::new(*origin, badge_size), toast_rect)
                });
                if control_occluded || badge_occluded {
                    continue;
                }
            }
        }

        candidates_list.push((
            entry.id,
            entry.badge_ref,
            placement,
            label,
            anchor,
            badge_size,
        ));
    }

    // Deterministic visual order: top-to-bottom, then left-to-right, then id.
    candidates_list.sort_by(|left, right| {
        left.4
            .origin
            .y
            .0
            .total_cmp(&right.4.origin.y.0)
            .then_with(|| left.4.origin.x.0.total_cmp(&right.4.origin.x.0))
            .then_with(|| left.0.cmp(&right.0))
    });

    let slots: Vec<LabelSlot> = candidates_list
        .iter()
        .map(|(_, _, placement, _, anchor, size)| LabelSlot {
            anchor: *anchor,
            size: *size,
            placement: *placement,
        })
        .collect();

    let origins = place_labels(&slots, content);
    let mut next_items = Vec::with_capacity(candidates_list.len());
    let mut next_positions = HashMap::with_capacity(candidates_list.len());
    for ((id, badge_ref, _, label, _, _), pos) in candidates_list.into_iter().zip(origins) {
        next_positions.insert(id, (pos.x.0, pos.y.0));
        next_items.push(VisibleKeytip {
            id,
            badge_ref,
            label,
        });
    }
    (next_items, next_positions)
}

fn commit_keytip_sample(
    visible_items: RwSignal<Vec<VisibleKeytip>, LocalStorage>,
    positions: RwSignal<HashMap<u64, (f32, f32)>, LocalStorage>,
    next_items: Vec<VisibleKeytip>,
    next_positions: HashMap<u64, (f32, f32)>,
) {
    let positions_changed = positions
        .try_with_untracked(|cur| {
            cur.len() != next_positions.len()
                || next_positions.iter().any(|(id, (nx, ny))| {
                    cur.get(id).is_none_or(|(cx, cy)| {
                        (nx - cx).abs() > POSITION_EPSILON || (ny - cy).abs() > POSITION_EPSILON
                    })
                })
        })
        .unwrap_or(false);
    if positions_changed {
        let _ = positions.try_set(next_positions);
    }

    let items_changed = visible_items
        .try_with_untracked(|cur| {
            cur.len() != next_items.len()
                || cur
                    .iter()
                    .zip(&next_items)
                    .any(|(a, b)| a.id != b.id || a.label != b.label)
        })
        .unwrap_or(false);
    if items_changed {
        let _ = visible_items.try_set(next_items);
    }
}

/// Provides per-window passive `Ctrl` / `Alt` hold-to-reveal state and renders collision-free
/// floating keytip badges (`OverlayLayer::Toast`, `pointer-events: none`).
#[component]
pub fn KeytipHost(
    #[prop(optional)] active: Option<RwSignal<bool, LocalStorage>>,
    children: Children,
) -> impl IntoView {
    install_keytip_stylesheet();

    let registry = KeytipRegistry::mount_host(active);
    let window = registry.window;
    let held = registry.held;
    let active = registry.active;
    let suppressed_until_release = registry.suppressed_until_release;
    let effective_held = registry.effective_held;
    let hints = registry.hints;
    let modal_scopes = registry.modal_scopes;

    // If an external caller clears `active` to `false` (e.g. opening a menu overlay), suppress
    // the current hold until the next key transition without looping.
    let sync_active_fx = RenderEffect::new(move |prev_active: Option<bool>| {
        let now_active = active.get();
        if prev_active == Some(true)
            && !now_active
            && held.get_untracked().is_some()
            && modal_scopes.get_untracked().is_empty()
        {
            suppressed_until_release.set(true);
        }
        now_active
    });
    on_cleanup_local(move || drop(sync_active_fx));

    if let Some(window) = zgui::prelude::try_use_window() {
        let focus_edge_guard = window.on_focus_change(move |focused| {
            if !focused {
                registry.release();
            }
        });
        let window_focused = window.focused();
        let focus_watch = RenderEffect::new(move |_| {
            if !window_focused.get() {
                registry.release();
            }
        });
        on_cleanup_local(move || {
            drop(focus_edge_guard);
            drop(focus_watch);
        });
    }

    let host_ref = NodeRef::new();
    let _ = attach_window_root_listeners(host_ref, move |root| {
        let mut installed = Vec::with_capacity(2);
        if let Some(guard) = root.listen(
            events::KEY_DOWN,
            ListenerOptions::CAPTURE,
            move |ev: &mut EventCx<'_, events::KeyDown>| {
                let next = held_after_key_down(&ev.key, ev.modifiers);
                registry.set_held(next);
            },
        ) {
            installed.push(guard);
        }
        if let Some(guard) = root.listen(
            events::KEY_UP,
            ListenerOptions::CAPTURE,
            move |ev: &mut EventCx<'_, events::KeyUp>| {
                let next = held_after_key_up(&ev.key, ev.modifiers);
                registry.set_held(next);
            },
        ) {
            installed.push(guard);
        }
        installed
    });

    let overlay_ref = NodeRef::new();
    let observed_overlay = if current_host().is_some() {
        overlay_ref.observe_border_box_while(move || effective_held.try_get().flatten().is_some())
    } else {
        Signal::stored_local(None)
    };
    let visible_items: RwSignal<Vec<VisibleKeytip>, LocalStorage> = RwSignal::new_local(Vec::new());
    let positions: RwSignal<HashMap<u64, (f32, f32)>, LocalStorage> =
        RwSignal::new_local(HashMap::new());

    let tracking_fx = RenderEffect::new(move |_| {
        let Some(held_mod) = effective_held.get() else {
            commit_keytip_sample(visible_items, positions, Vec::new(), HashMap::new());
            return;
        };
        let _ = observed_overlay.try_get();
        let active_modals = modal_scopes.get();
        let staged = hints.get();
        let (next_items, next_positions) =
            sample_keytips(window, host_ref, held_mod, &active_modals, &staged, true);
        commit_keytip_sample(visible_items, positions, next_items, next_positions);
    });

    on_cleanup_local(move || {
        drop(tracking_fx);
    });

    view! {
        box(node_ref = host_ref, class = "gds-keytip-host") {
            {children.into_view_once()}
            Portal(layer = OverlayLayer::Toast) {
                Show(when = move || effective_held.get().is_some()) {
                    box(node_ref = overlay_ref, class = "gds-keytip-overlay") {
                        for item in move || visible_items.get(), key = |item| (item.id, item.label.clone()) {
                            {render_positioned_keytip(item, positions)}
                        }
                    }
                }
            }
        }
    }
}

/// Compact mnemonic badge rendered next to keytip-enabled controls.
#[component]
pub fn KeytipBadge(
    #[prop(into)] chord: String,
    #[prop(into, optional)] class: Classes,
) -> impl IntoView {
    install_keytip_stylesheet();
    view! {
        text(class = "gds-keytip-badge", class = class) {{chord}}
    }
}
