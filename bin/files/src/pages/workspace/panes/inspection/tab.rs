//! Shared lifecycle phase wrapper, deferred focus handle, and alert feedback views for
//! Properties editor tabs.

use std::cell::RefCell;

use gds::i18n;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Owner, RwSignal, Signal};
use zgui::view;
use zgui::view::{FrameHandle, request_frame};
use zgui::vocab::Role;

use super::editor::TabPhase;

/// Copyable reactive wrapper around a tab's [`TabPhase`] signal, centralizing loading/saving/ready
/// queries and derived UI state signals across Properties editor tabs.
#[derive(Clone, Copy)]
pub(super) struct TabPhaseSignal(RwSignal<TabPhase, LocalStorage>);

impl TabPhaseSignal {
    pub(super) fn new(initial: TabPhase) -> Self {
        Self(RwSignal::new_local(initial))
    }

    pub(super) fn get(self) -> Option<TabPhase> {
        self.0.try_get()
    }

    fn set(self, phase: TabPhase) {
        let _ = self.0.try_set(phase);
    }

    pub(super) fn set_ready(self) {
        self.set(TabPhase::Ready { error: None });
    }

    pub(super) fn set_error(self, message: Option<String>) {
        self.set(TabPhase::Ready { error: message });
    }

    pub(super) fn set_unavailable(self, message: String) {
        self.set(TabPhase::Unavailable(message));
    }

    pub(super) fn set_saving(self) {
        self.set(TabPhase::Saving);
    }

    pub(super) fn is_loading(self) -> bool {
        self.0.try_with(TabPhase::is_loading).unwrap_or(false)
    }

    pub(super) fn is_saving(self) -> bool {
        self.0.try_with(TabPhase::is_saving).unwrap_or(false)
    }

    pub(super) fn is_saving_untracked(self) -> bool {
        self.0
            .try_with_untracked(TabPhase::is_saving)
            .unwrap_or(false)
    }

    pub(super) fn is_ready(self) -> bool {
        self.0.try_with(TabPhase::is_ready).unwrap_or(false)
    }

    pub(super) fn is_ready_untracked(self) -> bool {
        self.0
            .try_with_untracked(TabPhase::is_ready)
            .unwrap_or(false)
    }

    pub(super) fn has_error(self) -> bool {
        self.0
            .try_with(|phase| phase.error().is_some())
            .unwrap_or(false)
    }

    pub(super) fn saving_signal(self) -> Signal<bool, LocalStorage> {
        Signal::derive_local(move || self.is_saving())
    }

    pub(super) fn not_ready_signal(self) -> Signal<bool, LocalStorage> {
        Signal::derive_local(move || !self.is_ready())
    }

    pub(super) fn invalid_signal(self) -> Signal<bool, LocalStorage> {
        Signal::derive_local(move || self.has_error())
    }
}

/// Manages focus targeting for a tab input that may be focused either synchronously once bound or
/// on the next animation frame right after tab activation.
pub(super) struct DeferredFocus {
    node: NodeRef,
    pending: RefCell<Option<FrameHandle>>,
}

impl DeferredFocus {
    pub(super) fn new() -> Self {
        Self {
            node: NodeRef::new(),
            pending: RefCell::new(None),
        }
    }

    pub(super) fn node(&self) -> NodeRef {
        self.node
    }

    pub(super) fn focus(&self, owner: &Owner) {
        if self.node.is_bound() {
            self.node.focus();
            return;
        }
        let node = self.node;
        let handle = owner.with(|| {
            request_frame(move |_| {
                node.focus();
            })
        });
        *self.pending.borrow_mut() = Some(handle);
    }
}

fn error_alert(class: &'static str, message: String) -> AnyView {
    AnyView::new(view! {
        text(class = class, a11y:role = Role::Alert) {{message}}
    })
}

/// Renders a reactive tab status/error line driven by `phase`, announcing error messages with
/// `Role::Alert` and optional localized status copy for loading, saving, or idle ready states.
pub(super) fn phase_feedback_view(
    phase: TabPhaseSignal,
    error_class: &'static str,
    note_class: &'static str,
    loading_key: Option<&'static str>,
    saving_key: Option<&'static str>,
    ready_hint_key: Option<&'static str>,
) -> AnyView {
    AnyView::new(move || match phase.get() {
        Some(TabPhase::Unavailable(err)) | Some(TabPhase::Ready { error: Some(err) }) => {
            Some(error_alert(error_class, err))
        }
        Some(TabPhase::Loading) => loading_key.map(|key| {
            AnyView::new(view! {
                text(class = note_class) {{i18n::text(key)}}
            })
        }),
        Some(TabPhase::Saving) => saving_key.or(ready_hint_key).map(|key| {
            AnyView::new(view! {
                text(class = note_class) {{i18n::text(key)}}
            })
        }),
        Some(TabPhase::Ready { error: None }) | None => ready_hint_key.map(|key| {
            AnyView::new(view! {
                text(class = note_class) {{i18n::text(key)}}
            })
        }),
    })
}
