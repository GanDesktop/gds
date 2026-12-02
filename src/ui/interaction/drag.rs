//! Floating pointer-tracked drag preview card (`Portal`) and drop target helpers.

mod content;
mod footer;
mod header;
mod icon;

pub use content::DragCardContent;
pub use footer::DragCardFooter;
pub use header::DragCardHeader;
pub use icon::{MAX_PREVIEW_ITEMS, render_drag_card_icon};

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
#[cfg(target_os = "linux")]
use std::sync::OnceLock;

use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal, Signal, UnsyncCallback};
use zgui::view::{AttrName, OverlayLayer, Portal, events};
use zgui::vocab::PointerButton;
use zgui::{component, css, view};

use crate::ui::support::node_css_bounds;

/// Pointer offset in CSS pixels separating the cursor from the floating [`DragCard`].
pub const POINTER_GAP: f32 = 12.0;

/// Fixed width in CSS pixels of a floating file drag preview card (`DragCard` and native
/// `DragIcon`).
pub const CARD_WIDTH: f32 = 248.0;

/// Minimum width in CSS pixels of a floating [`DragCard`].
pub const MIN_WIDTH: f32 = CARD_WIDTH;

/// Maximum width in CSS pixels of a floating [`DragCard`].
pub const MAX_WIDTH: f32 = CARD_WIDTH;

/// Pointer movement distance in CSS pixels required before a press promotes to an active drag.
pub const DRAG_THRESHOLD: f32 = 5.0;

const SHEET: &str = css!(
    r#"
    .gds-drag-portal-overlay {
        position: fixed;
        inset: 0;
        pointer-events: none;
    }

    .gds-drag-card.gds-drag-card {
        display: flex;
        flex-direction: column;
        overflow: hidden;
        width: 248px;
        min-width: 248px;
        max-width: 248px;
        box-sizing: border-box;
        padding: 0px;
        gap: 0px;
        border-radius: 8px;
        border: 1px solid var(--gds-border);
        background: var(--gds-panel);
        color: var(--gds-panel-foreground);
        font-family: var(--gds-font-sans);
        box-shadow: var(--gds-elevation-floating);
        user-select: none;
    }

    .gds-drag-card.gds-drag-card--floating {
        position: fixed;
        pointer-events: none;
    }

    .gds-drag-card__header.gds-drag-card__header {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 8px;
        min-width: 0px;
        padding: 6px 10px;
        border-bottom: 1px solid var(--gds-border);
        font-size: var(--gds-text-xs, 12px);
        font-weight: 600;
        color: var(--gds-panel-foreground);
    }

    .gds-drag-card__content.gds-drag-card__content {
        display: flex;
        flex-direction: column;
        gap: 3px;
        min-width: 0px;
        padding: 6px 10px;
        font-size: var(--gds-text-sm, 14px);
        color: var(--gds-panel-foreground);
        overflow-wrap: anywhere;
    }

    .gds-drag-card__footer.gds-drag-card__footer {
        display: flex;
        flex-direction: row;
        align-items: center;
        min-width: 0px;
        padding: 0px 10px 6px 10px;
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .gds-drop-target.gds-drop-target[data-drop-active="true"] {
        background: var(--gds-drag-target);
        outline: 1px solid var(--gds-primary);
        outline-offset: -1px;
    }
    "#
);

/// Installs the shared drag overlay and drop target stylesheet on the current window host.
pub fn install_drag_stylesheet() {
    if zgui::view::current_host().is_some() {
        crate::ui::styles::install_ui_stylesheets();
        zgui::view::install_stylesheet("gds-ui-drag", SHEET);
    }
}

/// Inline fixed-width drag preview card surface, shared between floating [`DragCard`] overlays and
/// offscreen native [`render_drag_card_icon`] snapshots.
#[component]
pub fn DragCardSurface(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_drag_stylesheet();
    view! {
        column(class = "gds-drag-card", class = class, {..attrs}) {
            {children.into_view_once()}
        }
    }
}

/// Floating preview surface displayed via [`Portal`] while an internal pointer drag is active.
#[component]
pub fn DragCard(
    #[prop(into, default = Signal::stored_local((0.0_f32, 0.0_f32)))] position: Signal<
        (f32, f32),
        LocalStorage,
    >,
    #[prop(optional)] offset: Option<(f32, f32)>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    children: Children,
) -> impl IntoView {
    install_drag_stylesheet();
    let coords = move || offset.unwrap_or_else(|| position.get());
    Portal::new(move || {
        AnyView::new(view! {
            box(class = "gds-drag-portal-overlay", a11y:hidden = true) {
                column(
                    class = "gds-drag-card gds-drag-card--floating",
                    class = class,
                    style:left = move || Some(format!("{}px", coords().0 + POINTER_GAP)),
                    style:top = move || Some(format!("{}px", coords().1 + POINTER_GAP)),
                    {..attrs}
                ) {
                    {children.into_view_once()}
                }
            }
        })
    })
    .layer(OverlayLayer::Popover)
}

/// Window-local reactive state controller coordinating a pointer-followed drag session.
pub struct DragOverlayState<T: Clone + 'static> {
    payload: RwSignal<Option<T>, LocalStorage>,
    position: RwSignal<(f32, f32), LocalStorage>,
    hovered_target: RwSignal<Option<String>, LocalStorage>,
}

impl<T: Clone + 'static> Clone for DragOverlayState<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Clone + 'static> Copy for DragOverlayState<T> {}

impl<T: Clone + 'static> Default for DragOverlayState<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone + 'static> DragOverlayState<T> {
    /// Creates an idle [`DragOverlayState`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            payload: RwSignal::new_local(None),
            position: RwSignal::new_local((0.0, 0.0)),
            hovered_target: RwSignal::new_local(None),
        }
    }

    /// Signal indicating whether a drag operation is currently in flight.
    #[must_use]
    pub fn is_active(self) -> Signal<bool, LocalStorage> {
        Signal::derive_local(move || self.payload.with(Option::is_some))
    }

    /// Reactive handle to the dragged payload, when active.
    #[must_use]
    pub fn payload(self) -> Signal<Option<T>, LocalStorage> {
        self.payload.into()
    }

    /// Current pointer coordinates in window CSS pixels.
    #[must_use]
    pub fn position(self) -> Signal<(f32, f32), LocalStorage> {
        self.position.into()
    }

    /// Optional identifier of the currently hovered drop target.
    #[must_use]
    pub fn hovered_target(self) -> Signal<Option<String>, LocalStorage> {
        self.hovered_target.into()
    }

    /// Starts a drag session with `payload` at CSS pointer coordinate `(x, y)`.
    pub fn begin(self, payload: T, x: f32, y: f32) {
        self.position.set((x, y));
        self.hovered_target.set(None);
        self.payload.set(Some(payload));
    }

    /// Updates the pointer coordinates during an active drag session.
    pub fn move_to(self, x: f32, y: f32) {
        self.position.set((x, y));
    }

    /// Sets the identifier of the currently hovered drop target.
    pub fn set_hovered_target(self, target: Option<String>) {
        self.hovered_target.set(target);
    }

    /// Completes the active drag session and returns its payload, clearing transient state.
    pub fn end(self) -> Option<T> {
        self.hovered_target.set(None);
        self.payload.try_update(Option::take).flatten()
    }

    /// Cancels any active drag session without delivering a drop payload.
    pub fn cancel(self) {
        self.hovered_target.set(None);
        self.payload.set(None);
    }

    /// Builds [`Attrs`] wiring pointer drag capture (after [`DRAG_THRESHOLD`] `5px` movement),
    /// movement updates, and release completion on a draggable source element.
    #[must_use]
    pub fn source_attrs(
        self,
        make_payload: impl Fn() -> Option<T> + 'static,
        on_drop: Option<UnsyncCallback<(T, (f32, f32))>>,
    ) -> Attrs {
        let armed: Rc<Cell<Option<(f32, f32)>>> = Rc::new(Cell::new(None));
        let armed_down = Rc::clone(&armed);
        let armed_move = Rc::clone(&armed);
        let armed_up = Rc::clone(&armed);
        let armed_cancel = Rc::clone(&armed);
        let make_payload = Rc::new(make_payload);

        Attrs::new()
            .listener(
                events::POINTER_DOWN,
                ListenerOptions::DEFAULT,
                move |ev: &mut EventCx<'_, events::PointerDown>| {
                    if ev.button != Some(PointerButton::Primary) {
                        return;
                    }
                    armed_down.set(Some((ev.position.x.0, ev.position.y.0)));
                },
            )
            .listener(
                events::POINTER_MOVE,
                ListenerOptions::DEFAULT,
                move |ev: &mut EventCx<'_, events::PointerMove>| {
                    let pos = (ev.position.x.0, ev.position.y.0);
                    if !self.payload.with_untracked(Option::is_some) {
                        if let Some(start) = armed_move.get()
                            && (pos.0 - start.0).hypot(pos.1 - start.1) >= DRAG_THRESHOLD
                        {
                            armed_move.set(None);
                            if let Some(payload) = make_payload() {
                                ev.capture_pointer();
                                self.begin(payload, pos.0, pos.1);
                            }
                        }
                        return;
                    }
                    self.move_to(pos.0, pos.1);
                },
            )
            .listener(
                events::POINTER_UP,
                ListenerOptions::DEFAULT,
                move |ev: &mut EventCx<'_, events::PointerUp>| {
                    if ev.button != Some(PointerButton::Primary) {
                        return;
                    }
                    armed_up.set(None);
                    if self.payload.with_untracked(Option::is_some) {
                        ev.release_pointer();
                        let pos = (ev.position.x.0, ev.position.y.0);
                        self.move_to(pos.0, pos.1);
                        if let Some(payload) = self.end()
                            && let Some(on_drop) = on_drop
                        {
                            on_drop.run((payload, pos));
                        }
                    }
                },
            )
            .listener(
                events::POINTER_CANCEL,
                ListenerOptions::DEFAULT,
                move |ev: &mut EventCx<'_, events::PointerCancel>| {
                    armed_cancel.set(None);
                    if self.payload.with_untracked(Option::is_some) {
                        ev.release_pointer();
                        self.cancel();
                    }
                },
            )
    }
}

/// Returns `true` when window CSS pointer coordinate `(x, y)` lies inside `node`'s rendered box.
#[must_use]
pub fn drop_hit_test(node: &NodeRef, position: (f32, f32)) -> bool {
    let Some(bounds) = node_css_bounds(node) else {
        return false;
    };
    let left = bounds.origin.x.0;
    let top = bounds.origin.y.0;
    position.0 >= left
        && position.0 <= left + bounds.size.width.0
        && position.1 >= top
        && position.1 <= top + bounds.size.height.0
}

/// MIME type used by `org.freedesktop.portal.FileTransfer` for sandboxed file transfers.
pub const PORTAL_FILE_TRANSFER_MIME: &str = "application/vnd.portal.filetransfer";

fn is_sandboxed_process() -> bool {
    #[cfg(target_os = "linux")]
    {
        static SANDBOXED: OnceLock<bool> = OnceLock::new();
        *SANDBOXED.get_or_init(|| {
            std::path::Path::new("/.flatpak-info").exists() || std::env::var_os("SNAP").is_some()
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn preferred_file_drop_mime(ev: &zgui::vocab::DropEvent) -> Option<&'static str> {
    if is_sandboxed_process() && ev.offers_portal_file_transfer() {
        Some(PORTAL_FILE_TRANSFER_MIME)
    } else if !ev.paths.is_empty() || ev.offers_mime("text/uri-list") {
        Some("text/uri-list")
    } else if ev.offers_portal_file_transfer() {
        Some(PORTAL_FILE_TRANSFER_MIME)
    } else {
        None
    }
}

/// One external OS file drop delivered onto a drop target, carrying the negotiated action and
/// protocol completion handle.
pub struct ExternalFileDrop {
    /// Local file paths decoded from `text/uri-list`.
    pub paths: Vec<PathBuf>,
    /// Media types advertised by the drag source.
    pub mime_types: Vec<String>,
    /// Raw bytes transferred for the negotiated MIME type, when available.
    pub payload: Option<DragMime>,
    /// Final action settled by the compositor (`Copy`, `Move`, or `None` when unspecified).
    pub action: Option<DragAction>,
    /// Pointer coordinates in CSS pixels at release.
    pub position: (f32, f32),
    /// Protocol completion token; call [`DropHandle::complete`] only once the operation succeeds.
    pub handle: Option<DropHandle>,
}

impl ExternalFileDrop {
    /// Whether the drag source advertised `application/vnd.portal.filetransfer`.
    #[must_use]
    pub fn offers_portal_file_transfer(&self) -> bool {
        self.mime_types
            .iter()
            .any(|mime| mime.eq_ignore_ascii_case(PORTAL_FILE_TRANSFER_MIME))
            || self.portal_transfer_payload().is_some()
    }

    /// Raw bytes when the negotiated drop payload is `application/vnd.portal.filetransfer`.
    #[must_use]
    pub fn portal_transfer_payload(&self) -> Option<&[u8]> {
        self.payload
            .as_ref()
            .filter(|entry| {
                entry
                    .mime_type
                    .eq_ignore_ascii_case(PORTAL_FILE_TRANSFER_MIME)
            })
            .map(|entry| entry.bytes.as_slice())
    }
}

/// Negotiation policy advertised by a file drop target during hover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileDropOptions {
    /// Actions allowed when files are dropped onto this target.
    pub supported_actions: DragActions,
    /// Action preferred by default when keyboard modifiers do not override it.
    pub preferred_action: Option<DragAction>,
}

impl FileDropOptions {
    /// Accepts only copying (for example pasting file paths into a terminal).
    #[must_use]
    pub const fn copy_only() -> Self {
        Self {
            supported_actions: DragActions::COPY,
            preferred_action: Some(DragAction::Copy),
        }
    }

    /// Accepts both copying and moving, preferring `preferred` when no modifier overrides it.
    #[must_use]
    pub const fn copy_or_move(preferred: DragAction) -> Self {
        Self {
            supported_actions: DragActions::COPY.union(DragActions::MOVE),
            preferred_action: Some(preferred),
        }
    }
}

/// How a [`FileDropTarget`] responds to an incoming drag hover or drop event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileDropBehavior {
    /// Accept the drag, negotiate MIME/actions, and activate the target's hover highlight.
    Accept,
    /// Accept the drag at the protocol level without activating the hover highlight (for example,
    /// a same-directory move that stays silent unless a modifier switches it to Copy).
    AcceptQuiet,
    /// Reject the drag at this target and stop propagation.
    Reject,
    /// Ignore the event at this target so an ancestor drop zone (such as a list insertion gap)
    /// can handle it.
    PassThrough,
}

/// Why [`file_drop_target_attrs`] rejected an incoming `DROP` event before invoking `on_drop`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileDropRejection {
    /// The target's evaluator returned [`FileDropBehavior::Reject`].
    Disallowed,
    /// The dropped payload contained no readable local file paths.
    EmptyPaths,
}

/// Configuration for [`file_drop_target_attrs`].
pub struct FileDropTarget {
    /// Whether an in-window drag is hovering over this target.
    pub active: Signal<bool, LocalStorage>,
    /// Actions advertised to the compositor during `drag_enter` / `drag_over`.
    pub options: FileDropOptions,
    /// Optional dynamic evaluator checked on hover and drop. Defaults to
    /// [`FileDropBehavior::Accept`].
    pub evaluate: Option<Rc<dyn Fn(&zgui::vocab::DropEvent) -> FileDropBehavior>>,
    /// Optional hover transition callback (`true` on accepted enter, `false` on leave/drop).
    pub on_hover_change: Option<UnsyncCallback<bool>>,
    /// Handler invoked on drop with decoded paths, negotiated action, and [`DropHandle`].
    pub on_drop: Option<UnsyncCallback<ExternalFileDrop>>,
    /// Optional callback invoked when an incoming `DROP` is rejected before `on_drop` runs.
    pub on_reject: Option<UnsyncCallback<FileDropRejection>>,
}

/// Attaches `.gds-drop-target` active state tracking, dynamic MIME/action negotiation, and OS
/// external file drop listeners onto a destination element.
#[must_use]
pub fn file_drop_target_attrs(target: FileDropTarget) -> Attrs {
    install_drag_stylesheet();
    let FileDropTarget {
        active,
        options,
        evaluate,
        on_hover_change,
        on_drop,
        on_reject,
    } = target;

    let external_hover = RwSignal::new_local(false);
    let is_active = Signal::derive_local(move || active.get() || external_hover.get());
    let set_hover = move |next: bool| {
        if external_hover.get_untracked() != next {
            external_hover.set(next);
            if let Some(cb) = on_hover_change {
                cb.run(next);
            }
        }
    };

    let enter_eval = evaluate.clone();
    let over_eval = evaluate.clone();
    let drop_eval = evaluate;

    Attrs::new()
        .class_toggle(zgui::view::ClassName::new("gds-drop-target"), true)
        .attribute(AttrName::new("data-drop-active"), move || {
            is_active.get().then(|| "true".to_owned())
        })
        .listener(
            events::DRAG_ENTER,
            ListenerOptions::DEFAULT,
            move |ev: &mut EventCx<'_, events::DragEnter>| {
                let behavior = enter_eval
                    .as_ref()
                    .map_or(FileDropBehavior::Accept, |eval| eval(ev));
                match behavior {
                    FileDropBehavior::PassThrough => {
                        set_hover(false);
                    }
                    FileDropBehavior::Accept | FileDropBehavior::AcceptQuiet => {
                        if let Some(mime) = preferred_file_drop_mime(ev) {
                            set_hover(behavior == FileDropBehavior::Accept);
                            ev.accept_drag(DragDecision::accept(
                                mime,
                                options.supported_actions,
                                options.preferred_action,
                            ));
                            ev.prevent_default();
                        } else {
                            set_hover(false);
                            ev.accept_drag(DragDecision::reject());
                        }
                    }
                    FileDropBehavior::Reject => {
                        set_hover(false);
                        ev.accept_drag(DragDecision::reject());
                    }
                }
            },
        )
        .listener(
            events::DRAG_OVER,
            ListenerOptions::DEFAULT,
            move |ev: &mut EventCx<'_, events::DragOver>| {
                let behavior = over_eval
                    .as_ref()
                    .map_or(FileDropBehavior::Accept, |eval| eval(ev));
                match behavior {
                    FileDropBehavior::PassThrough => {
                        set_hover(false);
                        return;
                    }
                    FileDropBehavior::Accept | FileDropBehavior::AcceptQuiet => {
                        if let Some(mime) = preferred_file_drop_mime(ev) {
                            set_hover(behavior == FileDropBehavior::Accept);
                            ev.accept_drag(DragDecision::accept(
                                mime,
                                options.supported_actions,
                                options.preferred_action,
                            ));
                            ev.prevent_default();
                        } else {
                            set_hover(false);
                            ev.accept_drag(DragDecision::reject());
                        }
                    }
                    FileDropBehavior::Reject => {
                        set_hover(false);
                        ev.accept_drag(DragDecision::reject());
                    }
                }
                ev.stop_propagation();
            },
        )
        .listener(events::DRAG_LEAVE, ListenerOptions::DEFAULT, move |_| {
            set_hover(false);
        })
        .listener(
            events::DROP,
            ListenerOptions::DEFAULT,
            move |ev: &mut EventCx<'_, events::Drop>| {
                set_hover(false);
                let behavior = drop_eval
                    .as_ref()
                    .map_or(FileDropBehavior::Accept, |eval| eval(ev));
                match behavior {
                    FileDropBehavior::PassThrough => return,
                    FileDropBehavior::Reject => {
                        if let Some(handle) = ev.take_drop_handle() {
                            handle.reject();
                        }
                        if let Some(on_reject) = on_reject {
                            on_reject.run(FileDropRejection::Disallowed);
                        }
                        ev.stop_propagation();
                        return;
                    }
                    FileDropBehavior::Accept | FileDropBehavior::AcceptQuiet => {}
                }
                let Some(on_drop) = on_drop else {
                    return;
                };
                let handle = ev.take_drop_handle();
                let has_portal = ev.offers_portal_file_transfer()
                    || ev.payload_for(PORTAL_FILE_TRANSFER_MIME).is_some();
                if ev.paths.is_empty() && !has_portal {
                    if let Some(handle) = handle {
                        handle.reject();
                    }
                    if let Some(on_reject) = on_reject {
                        on_reject.run(FileDropRejection::EmptyPaths);
                    }
                    ev.stop_propagation();
                    return;
                }
                let pos = (ev.position.x.0, ev.position.y.0);
                on_drop.run(ExternalFileDrop {
                    paths: ev.paths.clone(),
                    mime_types: ev.mime_types.clone(),
                    payload: ev.payload.clone(),
                    action: ev.action,
                    position: pos,
                    handle,
                });
                ev.prevent_default();
                ev.stop_propagation();
            },
        )
}

/// Attaches `.gds-drop-target` active state tracking and copy-only OS external file drop
/// listeners onto a destination element.
#[must_use]
pub fn drop_target_attrs(
    active: Signal<bool, LocalStorage>,
    on_external_drop: Option<UnsyncCallback<(Vec<PathBuf>, (f32, f32))>>,
) -> Attrs {
    let on_drop = on_external_drop.map(|cb| {
        UnsyncCallback::new(move |drop: ExternalFileDrop| {
            if drop.paths.is_empty() {
                if let Some(handle) = drop.handle {
                    handle.reject();
                }
                return;
            }
            cb.run((drop.paths, drop.position));
            if let Some(handle) = drop.handle {
                handle.complete();
            }
        })
    });
    file_drop_target_attrs(FileDropTarget {
        active,
        options: FileDropOptions::copy_only(),
        evaluate: None,
        on_hover_change: None,
        on_drop,
        on_reject: None,
    })
}

#[cfg(test)]
mod tests;
