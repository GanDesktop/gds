//! In-window and native drag session lifecycle, rejection tracking, and window root listener wiring.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use gds::ui::{IconName, drag::DRAG_THRESHOLD};
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, Signal, StoredValue, on_cleanup_local, prelude::GetValue};
use zgui::view;
use zgui::view::{EventCx, ListenerGuard, ListenerOptions, events};
use zgui::vocab::{Key, NamedKey, PointerButton};

use super::DragCoordinator;
use super::geometry::{QUICK_ACCESS_ZONE_KEY, SidebarGapSection, distance};
use super::registry::TargetKind;
use super::snapshot::{
    ArmedDrag, FileDrag, FileDropOutcome, QuickAccessDragPreview, QuickAccessReorder,
    TabDragPreview, TabDropAction, WindowDragPayload,
};
use crate::{
    entities::file::directory::Entry,
    pages::workspace::{
        operations::Lifecycle,
        state::{
            context::{Context, WeakContext, local_memo},
            drag_sources::DragWindow,
        },
    },
    shared::i18n,
};

/// Maximum elapsed time between Wayland `wl_data_device.leave` on a rejected Files drop target and
/// the paired `wl_data_source.cancelled` emitted on pointer release.
pub(in super::super) const REJECT_CANCEL_WINDOW: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum DragRejectReason {
    IntoSelf,
    UnsupportedDestination,
}

impl DragRejectReason {
    pub(in super::super) fn message(self) -> String {
        match self {
            Self::IntoSelf => i18n::text_untracked("drop-into-self"),
            Self::UnsupportedDestination => i18n::text_untracked("drop-unsupported-destination"),
        }
    }
}

/// Synchronized compositor-managed native drag session handle and its dragged local paths.
#[derive(Default)]
pub(super) struct NativeDragState {
    session: Cell<Option<DragSessionId>>,
    paths: RefCell<Vec<PathBuf>>,
}

impl NativeDragState {
    fn begin(&self, session: DragSessionId, paths: Vec<PathBuf>) {
        self.session.set(Some(session));
        *self.paths.borrow_mut() = paths;
    }

    fn matches(&self, session: DragSessionId) -> bool {
        self.session.get() == Some(session)
    }

    fn is_active(&self) -> bool {
        self.session.get().is_some()
    }

    fn finish(&self) -> Vec<PathBuf> {
        self.session.set(None);
        std::mem::take(&mut *self.paths.borrow_mut())
    }
}

struct PendingDragRejection {
    reason: DragRejectReason,
    target_window: DragWindow,
    target: Option<WeakContext>,
    left_at: Option<Instant>,
}

impl PendingDragRejection {
    fn is_active_at(&self, now: Instant) -> bool {
        self.left_at
            .is_none_or(|left| now.saturating_duration_since(left) <= REJECT_CANCEL_WINDOW)
    }
}

impl DragCoordinator {
    pub(in super::super) fn cancel_all(&self) {
        *self.armed.borrow_mut() = None;
        self.clear_external_spring();
        self.clear_sidebar_gap();
        self.set_copy_modifier(false);
        self.overlay.cancel();
    }

    pub(in super::super) fn cancel_active_drag(&self) -> bool {
        if self.overlay.payload().get_untracked().is_none() {
            return false;
        }
        self.cancel_all();
        true
    }

    pub(in super::super) fn is_drag_active(&self) -> Signal<bool, LocalStorage> {
        self.overlay.is_active()
    }

    pub(in super::super) fn hovered_signal(
        &self,
        target_key: String,
    ) -> Signal<bool, LocalStorage> {
        let overlay = self.overlay;
        Signal::derive_local(move || overlay.hovered_target().get().as_deref() == Some(&target_key))
    }

    pub(in super::super) fn dragging_tab_signal(&self, id: u64) -> Signal<bool, LocalStorage> {
        let overlay = self.overlay;
        Signal::derive_local(move || {
            overlay.payload().with(
                |payload| matches!(payload, Some(WindowDragPayload::Tab(tab)) if tab.id == id),
            )
        })
    }

    pub(in super::super) fn dragging_quick_access_signal(
        &self,
        path: PathBuf,
    ) -> Signal<bool, LocalStorage> {
        let overlay = self.overlay;
        Signal::derive_local(move || {
            overlay.payload().with(|payload| {
                matches!(
                    payload,
                    Some(WindowDragPayload::QuickAccess(item)) if item.path == path
                )
            })
        })
    }

    pub(in super::super) fn render_overlay(
        &self,
        render_payload: impl Fn(
            WindowDragPayload,
            Signal<(f32, f32), LocalStorage>,
            Signal<bool, LocalStorage>,
        ) -> AnyView
        + 'static,
    ) -> AnyView {
        let overlay = self.overlay;
        let copy_modifier = self.copy_modifier;
        let copy_mode = local_memo(move || copy_modifier.get());

        AnyView::new(view! {
            {{move || {
                overlay
                    .payload()
                    .get()
                    .map(|payload| render_payload(payload, overlay.position(), copy_mode))
            }}}
        })
    }

    pub(in super::super) fn begin_native_drag(
        &self,
        ctx: &Context,
        session: DragSessionId,
        paths: Vec<PathBuf>,
        all_directories: bool,
    ) {
        if !ctx.drag().sources.is_open() {
            return;
        }
        self.rejections.begin(ctx.drag().sources.window);
        ctx.drag()
            .sources
            .set(paths.iter().cloned(), all_directories);
        self.native.begin(session, paths);
        ctx.drag().native_active.set(true);
    }

    fn handle_drag_source_event(&self, weak: &WeakContext, event: DragSourceEvent) {
        if !self.native.matches(event.session()) {
            return;
        }
        let Some(ctx) = weak.upgrade().filter(|ctx| ctx.drag().sources.is_open()) else {
            return;
        };
        let source = ctx.drag().sources.window;
        match event {
            DragSourceEvent::TargetMime {
                mime_type: Some(_), ..
            } => {
                self.rejections.clear_if_left(source);
                return;
            }
            DragSourceEvent::Dropped { .. } => {
                self.rejections.clear_for_source(source);
                return;
            }
            DragSourceEvent::TargetMime {
                mime_type: None, ..
            }
            | DragSourceEvent::ActionChanged { .. } => return,
            DragSourceEvent::Finished { .. } | DragSourceEvent::Cancelled { .. } => {}
            _ => return,
        }
        let dragged_paths = self.native.finish();
        self.clear_sidebar_gap();
        let rejected = if matches!(event, DragSourceEvent::Cancelled { .. }) {
            self.rejections.take(source, Instant::now())
        } else {
            None
        };
        self.rejections.finish(source);
        ctx.drag().native_active.set(false);
        ctx.drag().sources.clear();
        // Do not unlink source paths on Move finish: for local `text/uri-list`,
        // the destination file manager (GDS, Nautilus, Dolphin) already moved them.
        if matches!(
            event,
            DragSourceEvent::Finished {
                action: Some(DragAction::Move),
                ..
            }
        ) && !dragged_paths.is_empty()
        {
            Lifecycle(&ctx).refresh_affected(&dragged_paths);
        }
        if let Some((reason, target)) = rejected {
            report_drag_rejection(&ctx, reason, target);
        }
    }

    fn has_overlay(&self, pred: impl FnOnce(&WindowDragPayload) -> bool) -> bool {
        self.overlay
            .payload()
            .with_untracked(|payload| payload.as_ref().is_some_and(pred))
    }

    fn arm_primary(
        &self,
        ev: &EventCx<'_, events::PointerDown>,
        build: impl FnOnce((f32, f32)) -> ArmedDrag,
    ) {
        if ev.button != Some(PointerButton::Primary) {
            return;
        }
        let armed = build((ev.position.x.0, ev.position.y.0));
        *self.armed.borrow_mut() = Some(armed);
    }

    fn take_promoted_armed<T>(
        &self,
        pos: (f32, f32),
        extract: impl FnOnce(&ArmedDrag, (f32, f32)) -> Option<T>,
    ) -> Option<T> {
        let promoted = self
            .armed
            .borrow()
            .as_ref()
            .and_then(|armed| extract(armed, pos));
        if promoted.is_some() {
            *self.armed.borrow_mut() = None;
        }
        promoted
    }

    fn end_active_drag<T>(
        &self,
        ev: &mut EventCx<'_, events::PointerUp>,
        disarm: impl FnOnce(&ArmedDrag) -> bool,
        matches_payload: impl FnOnce(&WindowDragPayload) -> bool,
        extract: impl FnOnce(WindowDragPayload) -> Option<T>,
    ) -> Option<(T, (f32, f32))> {
        if ev.button != Some(PointerButton::Primary) {
            return None;
        }
        if self.armed.borrow().as_ref().is_some_and(disarm) {
            *self.armed.borrow_mut() = None;
        }
        if !self.has_overlay(matches_payload) {
            return None;
        }
        ev.release_pointer();
        let pos = (ev.position.x.0, ev.position.y.0);
        self.overlay.end().and_then(extract).map(|item| (item, pos))
    }

    pub(in super::super) fn arm_tab_drag(
        &self,
        id: u64,
        pinned: bool,
        ev: &EventCx<'_, events::PointerDown>,
        grab_offset: impl FnOnce((f32, f32)) -> (f32, f32),
    ) {
        self.arm_primary(ev, |start| ArmedDrag::Tab {
            id,
            pinned,
            start,
            grab_offset: grab_offset(start),
        });
    }

    pub(in super::super) fn move_tab_drag(
        &self,
        id: u64,
        pinned: bool,
        build_preview: impl FnOnce(bool, (f32, f32)) -> TabDragPreview,
        can_add_quick_access: impl FnOnce() -> bool,
        ev: &mut EventCx<'_, events::PointerMove>,
    ) {
        let pos = (ev.position.x.0, ev.position.y.0);
        if let Some((armed_pinned, grab_offset)) =
            self.take_promoted_armed(pos, |armed, pos| match armed {
                ArmedDrag::Tab {
                    id: armed_id,
                    pinned: armed_pinned,
                    start,
                    grab_offset,
                } if *armed_id == id && distance(*start, pos) >= DRAG_THRESHOLD => {
                    Some((*armed_pinned, *grab_offset))
                }
                _ => None,
            })
        {
            ev.capture_pointer();
            self.overlay.begin(
                WindowDragPayload::Tab(build_preview(armed_pinned, grab_offset)),
                pos.0,
                pos.1,
            );
        }
        if self.has_overlay(|p| matches!(p, WindowDragPayload::Tab(_))) {
            self.overlay.move_to(pos.0, pos.1);
            let hovered = self
                .hit_tab(pos)
                .filter(|tab| tab.pinned == pinned)
                .map(|tab| format!("tab:{}", tab.id))
                .or_else(|| {
                    (self.hit_quick_access_zone(pos) && can_add_quick_access())
                        .then(|| QUICK_ACCESS_ZONE_KEY.to_owned())
                });
            self.overlay.set_hovered_target(hovered);
        }
    }

    pub(in super::super) fn finish_tab_drag(
        &self,
        id: u64,
        ev: &mut EventCx<'_, events::PointerUp>,
    ) -> Option<TabDropAction> {
        let (from_id, pos) = self.end_active_drag(
            ev,
            |armed| matches!(armed, ArmedDrag::Tab { id: armed_id, .. } if *armed_id == id),
            |p| matches!(p, WindowDragPayload::Tab(_)),
            |p| match p {
                WindowDragPayload::Tab(TabDragPreview { id, .. }) => Some(id),
                _ => None,
            },
        )?;
        if let Some(target_tab) = self.hit_tab(pos)
            && target_tab.id != from_id
        {
            return Some(TabDropAction::Reorder {
                from_id,
                to_id: target_tab.id,
            });
        }
        self.hit_quick_access_zone(pos)
            .then_some(TabDropAction::AddQuickAccess { tab_id: from_id })
    }

    pub(in super::super) fn arm_quick_access_drag(
        &self,
        path: &Path,
        icon: IconName,
        label: &str,
        ev: &EventCx<'_, events::PointerDown>,
        grab_offset: impl FnOnce((f32, f32)) -> (f32, f32),
    ) {
        self.arm_primary(ev, |start| ArmedDrag::QuickAccess {
            path: path.to_path_buf(),
            icon,
            label: label.to_owned(),
            start,
            grab_offset: grab_offset(start),
        });
    }

    pub(in super::super) fn move_quick_access_drag(
        &self,
        path: &Path,
        is_selected: impl FnOnce(&Path) -> bool,
        ev: &mut EventCx<'_, events::PointerMove>,
    ) {
        let pos = (ev.position.x.0, ev.position.y.0);
        if let Some((armed_path, armed_icon, armed_label, grab_offset)) =
            self.take_promoted_armed(pos, |armed, pos| match armed {
                ArmedDrag::QuickAccess {
                    path: armed_path,
                    icon: armed_icon,
                    label: armed_label,
                    start,
                    grab_offset,
                } if armed_path.as_path() == path && distance(*start, pos) >= DRAG_THRESHOLD => {
                    Some((
                        armed_path.clone(),
                        *armed_icon,
                        armed_label.clone(),
                        *grab_offset,
                    ))
                }
                _ => None,
            })
        {
            let selected = is_selected(&armed_path);
            let payload = WindowDragPayload::QuickAccess(QuickAccessDragPreview {
                path: armed_path,
                icon: armed_icon,
                label: armed_label,
                selected,
                grab_offset,
            });
            ev.capture_pointer();
            self.overlay.begin(payload, pos.0, pos.1);
        }
        if self.has_overlay(|p| matches!(p, WindowDragPayload::QuickAccess(_))) {
            self.overlay.move_to(pos.0, pos.1);
            let hovered = self
                .hit_quick_access_row(pos)
                .map(|row| format!("qa:{}", row.path.display()));
            self.overlay.set_hovered_target(hovered);
        }
    }

    pub(in super::super) fn finish_quick_access_drag(
        &self,
        path: &Path,
        ev: &mut EventCx<'_, events::PointerUp>,
    ) -> Option<QuickAccessReorder> {
        let (from_path, pos) = self.end_active_drag(
            ev,
            |armed| {
                matches!(
                    armed,
                    ArmedDrag::QuickAccess { path: armed_path, .. } if armed_path.as_path() == path
                )
            },
            |p| matches!(p, WindowDragPayload::QuickAccess(_)),
            |p| match p {
                WindowDragPayload::QuickAccess(QuickAccessDragPreview { path, .. }) => Some(path),
                _ => None,
            },
        )?;
        ev.stop_propagation();
        self.hit_quick_access_row(pos)
            .filter(|target| target.path != from_path)
            .map(|target| QuickAccessReorder {
                from: from_path,
                to: target.path,
            })
    }

    pub(in super::super) fn arm_file_drag(
        &self,
        ctx: &Context,
        entry: &Entry,
        ev: &EventCx<'_, events::PointerDown>,
    ) {
        self.arm_primary(ev, |start| {
            self.row_pressed.set(true);
            let tab_id = ctx.read_untracked(|state| state.tab().id);
            ArmedDrag::File {
                entry: entry.clone(),
                tab_id,
                start,
            }
        });
    }

    pub(in super::super) fn move_file_drag(
        self: &Rc<Self>,
        ctx: &Context,
        ev: &mut EventCx<'_, events::PointerMove>,
        materialize: impl FnOnce(u64, &Entry) -> Option<FileDrag>,
        try_native: impl FnOnce(&FileDrag, &[PathBuf]) -> bool,
    ) {
        let pos = (ev.position.x.0, ev.position.y.0);
        self.set_copy_modifier(ev.modifiers.control());
        if let Some((entry, tab_id)) = self.take_promoted_armed(pos, |armed, pos| match armed {
            ArmedDrag::File {
                entry,
                tab_id,
                start,
            } if distance(*start, pos) >= DRAG_THRESHOLD => Some((entry.clone(), *tab_id)),
            _ => None,
        }) && let Some(drag) = materialize(tab_id, &entry)
        {
            let paths = drag.paths();
            if try_native(&drag, &paths) {
                return;
            }
            ctx.drag().sources.set(paths, drag.all_directories());
            ev.capture_pointer();
            self.overlay
                .begin(WindowDragPayload::Files(drag), pos.0, pos.1);
        }
        if self.has_overlay(|p| matches!(p, WindowDragPayload::Files(_))) {
            self.overlay.move_to(pos.0, pos.1);
            self.update_file_drag_hover(ctx, pos);
        }
    }

    pub(in super::super) fn finish_file_drag(
        &self,
        ctx: &Context,
        ev: &mut EventCx<'_, events::PointerUp>,
    ) -> Option<FileDropOutcome> {
        let (drag, pos) = self.end_active_drag(
            ev,
            |armed| matches!(armed, ArmedDrag::File { .. }),
            |p| matches!(p, WindowDragPayload::Files(_)),
            |p| match p {
                WindowDragPayload::Files(drag) => Some(drag),
                _ => None,
            },
        )?;
        self.clear_spring();
        self.clear_sidebar_gap();
        self.set_copy_modifier(false);
        ctx.drag().sources.clear();
        let all_dirs = drag.all_directories();
        if let Some(gap) = self
            .resolve_sidebar_gap(ctx, SidebarGapSection::Tabs, pos, all_dirs)
            .or_else(|| {
                self.resolve_sidebar_gap(ctx, SidebarGapSection::QuickAccess, pos, all_dirs)
            })
        {
            if !all_dirs {
                return None;
            }
            ev.stop_propagation();
            let kind = match gap.section {
                SidebarGapSection::Tabs => TargetKind::TabGap(gap.index),
                SidebarGapSection::QuickAccess => TargetKind::QuickAccessGap(gap.index),
            };
            return Some(FileDropOutcome {
                drag,
                kind,
                copy: ev.modifiers.control(),
            });
        }
        let target = self.hit_drop_target(pos)?;
        ev.stop_propagation();
        Some(FileDropOutcome {
            drag,
            kind: target.kind,
            copy: ev.modifiers.control(),
        })
    }

    pub(in super::super) fn cancel_file_drag(
        &self,
        ctx: &Context,
        ev: &mut EventCx<'_, events::PointerCancel>,
    ) {
        ev.release_pointer();
        *self.armed.borrow_mut() = None;
        // When the compositor took over via `WindowHandle::start_drag`, `on_drag_source`
        // owns clearing the source registration on `Finished`/`Cancelled`.
        if !self.native.is_active() {
            ctx.drag().sources.clear();
            self.cancel_all();
        }
    }
}

/// Wayland reports rejection on the target window, then cancellation on the source.
#[derive(Default)]
pub(in super::super) struct DragRejections {
    source: Cell<Option<DragWindow>>,
    pending: RefCell<Option<PendingDragRejection>>,
}

impl DragRejections {
    pub(in super::super) fn begin(&self, source: DragWindow) {
        self.source.set(Some(source));
        self.clear();
    }

    pub(in super::super) fn record(
        &self,
        reason: DragRejectReason,
        target_window: DragWindow,
        target: Option<WeakContext>,
    ) {
        if self.source.get().is_some() {
            self.pending.replace(Some(PendingDragRejection {
                reason,
                target_window,
                target,
                left_at: None,
            }));
        }
    }

    pub(in super::super) fn clear(&self) {
        self.pending.take();
    }

    fn clear_for_source(&self, source: DragWindow) {
        if self.source.get() == Some(source) {
            self.clear();
        }
    }

    pub(in super::super) fn clear_if_left(&self, source: DragWindow) {
        if self.source.get() == Some(source)
            && self
                .pending
                .borrow()
                .as_ref()
                .is_some_and(|pending| pending.left_at.is_some())
        {
            self.clear();
        }
    }

    pub(in super::super) fn mark_left(&self, window: DragWindow, now: Instant) {
        if let Some(pending) = self.pending.borrow_mut().as_mut()
            && pending.target_window == window
            && pending.left_at.is_none()
        {
            pending.left_at = Some(now);
        }
    }

    pub(in super::super) fn take(
        &self,
        source: DragWindow,
        now: Instant,
    ) -> Option<(DragRejectReason, Option<WeakContext>)> {
        if self.source.get() != Some(source) {
            return None;
        }
        let pending = self.pending.take()?;
        pending
            .is_active_at(now)
            .then_some((pending.reason, pending.target))
    }

    pub(in super::super) fn finish(&self, source: DragWindow) {
        if self.source.get() == Some(source) {
            self.clear();
            self.source.set(None);
        }
    }

    fn close_window(&self, window: DragWindow) {
        self.finish(window);
        if self
            .pending
            .borrow()
            .as_ref()
            .is_some_and(|pending| pending.target_window == window)
        {
            self.clear();
        }
    }
}

pub(in super::super) fn record_pending_drag_rejection(ctx: &Context, reason: DragRejectReason) {
    coordinator_for(ctx).rejections.record(
        reason,
        ctx.drag().sources.window,
        Some(ctx.downgrade()),
    );
}

pub(in super::super) fn clear_pending_drag_rejection(ctx: &Context) {
    coordinator_for(ctx).rejections.clear();
}

fn report_drag_rejection(
    fallback: &Context,
    reason: DragRejectReason,
    target: Option<WeakContext>,
) {
    let notice = reason.message();
    if let Some(target_ctx) = target.and_then(|weak| weak.upgrade()) {
        target_ctx.report_notice(notice);
    } else {
        fallback.report_notice(notice);
    }
}

pub(in crate::pages::workspace) fn take_row_pointer_down(ctx: &Context) -> bool {
    coordinator_for(ctx).row_pressed.replace(false)
}

type WindowCoordinator = StoredValue<Rc<DragCoordinator>, LocalStorage>;

pub(in super::super) fn coordinator_for(ctx: &Context) -> Rc<DragCoordinator> {
    ctx.services()
        .owner
        .with(zgui::reactive::use_local_context::<WindowCoordinator>)
        .and_then(|slot| slot.try_get_value())
        .expect("drag coordinator installed with the workspace")
}

pub(in super::super) fn install_coordinator(ctx: &Context) {
    use crate::shared::lib::ApplicationService;
    let rejections = gds::app::Gds::current().with(|| {
        ApplicationService::<Rc<DragRejections>>::get().unwrap_or_else(|| {
            let rejections = Rc::new(DragRejections::default());
            ApplicationService::install(rejections.clone());
            rejections
        })
    });
    let window_key = ctx.drag().sources.window;
    ctx.services().owner.with(|| {
        let coord = Rc::new(DragCoordinator::new(rejections.clone()));
        zgui::reactive::provide_local_context(WindowCoordinator::new_local(coord.clone()));
        let root_node = ctx.focus().root;
        let weak = ctx.downgrade();
        let esc_coord = Rc::clone(&coord);
        let native_weak = ctx.downgrade();
        let cleanup_weak = ctx.downgrade();
        let native_coord = Rc::clone(&coord);
        let native_window = ctx.services().window.clone();
        let drag_source_guard = native_window.map(|window| {
            window.on_drag_source(move |event: DragSourceEvent| {
                native_coord.handle_drag_source_event(&native_weak, event);
            })
        });
        let root_guards: Rc<RefCell<Vec<ListenerGuard>>> = Rc::new(RefCell::new(Vec::new()));
        let root_guards_watch = Rc::clone(&root_guards);
        let attach_fx = RenderEffect::new(move |_| {
            if root_node.get().is_none() || !root_guards_watch.borrow().is_empty() {
                return;
            }
            let weak_inner = weak.clone();
            let coord_inner = Rc::clone(&esc_coord);
            let mut attached = Vec::with_capacity(5);
            let down_coord = Rc::clone(&esc_coord);
            if let Some(guard) = root_node.listen(
                events::POINTER_DOWN,
                ListenerOptions::CAPTURE,
                move |_: &mut EventCx<'_, events::PointerDown>| down_coord.row_pressed.set(false),
            ) {
                attached.push(guard);
            }
            let over_rejections = Rc::clone(&esc_coord.rejections);
            let leave_rejections = Rc::clone(&esc_coord.rejections);
            let gap_over_coord = Rc::clone(&esc_coord);
            let gap_leave_coord = Rc::clone(&esc_coord);
            if let Some(guard) = root_node.listen(
                events::KEY_DOWN,
                ListenerOptions::CAPTURE,
                move |ev: &mut EventCx<'_, events::KeyDown>| {
                    if ev.key != Key::Named(NamedKey::Escape) {
                        return;
                    }
                    if !coord_inner.cancel_active_drag() {
                        return;
                    }
                    if let Some(ctx) = weak_inner.upgrade() {
                        ctx.drag().sources.clear();
                    }
                    ev.prevent_default();
                    ev.stop_propagation();
                },
            ) {
                attached.push(guard);
            }
            // Clear any previous drop-target rejection at the start of every drag-over pass;
            // a rejecting drop target re-records its reason during target/bubble dispatch.
            if let Some(guard) = root_node.listen(
                events::DRAG_OVER,
                ListenerOptions::CAPTURE,
                move |_: &mut EventCx<'_, events::DragOver>| {
                    over_rejections.clear();
                },
            ) {
                attached.push(guard);
            }
            // Any DRAG_OVER that bubbles up to the root without being claimed by a sidebar gap
            // target moved onto neutral chrome; clear the gap insertion indicator.
            if let Some(guard) = root_node.listen(
                events::DRAG_OVER,
                ListenerOptions::DEFAULT,
                move |_: &mut EventCx<'_, events::DragOver>| {
                    gap_over_coord.clear_sidebar_gap();
                },
            ) {
                attached.push(guard);
            }
            if let Some(guard) = root_node.listen(
                events::DRAG_LEAVE,
                ListenerOptions::DEFAULT,
                move |_: &mut EventCx<'_, events::DragLeave>| {
                    gap_leave_coord.clear_sidebar_gap();
                    leave_rejections.mark_left(window_key, Instant::now());
                },
            ) {
                attached.push(guard);
            }
            *root_guards_watch.borrow_mut() = attached;
        });

        on_cleanup_local(move || {
            drop(attach_fx);
            drop(drag_source_guard);
            root_guards.borrow_mut().clear();
            if let Some(ctx) = cleanup_weak.upgrade() {
                ctx.drag().native_active.set(false);
            }
            rejections.close_window(window_key);
        });
    });
}
