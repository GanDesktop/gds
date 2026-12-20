//! Window chrome, focus, pane navigation, notifications, and lazy settings helpers on [`Context`].

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use gds::{
    app::Gds,
    appearance::tokens::{COLLAPSED_SIDEBAR_WIDTH, SIDEBAR_WIDTH},
    ui::{
        notifications::{Level, Report},
        sidebar::{SidebarPresentation, SidebarState, use_sidebar_presentation},
    },
};
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, enter_non_reactive_zone, on_cleanup_local};

use super::Context;
use crate::{
    entities::{file::columns::Column, preferences},
    pages::workspace::state::{
        menus::Surface,
        model::{AddressPresentation, Pages, Pane},
        typeahead::TypeAhead,
        ui_flags::{AccordionSelection, FilterFocusMode, SidebarRegion, SidebarRow},
    },
};

/// Window layout dimensions, pane visibility flags, address-bar mode, and notice banner state.
pub(in crate::pages::workspace) struct ChromeLayout {
    pub pages: RwSignal<Pages, LocalStorage>,
    pub window_width: RwSignal<f32, LocalStorage>,
    pub window_height: RwSignal<f32, LocalStorage>,
    pub content_width: RwSignal<f32, LocalStorage>,
    pub column_widths: RwSignal<HashMap<Column, f32>, LocalStorage>,
    pub address_presentation: RwSignal<AddressPresentation, LocalStorage>,
    pub settings: LazySettings,
    pub details: RwSignal<bool, LocalStorage>,
    pub details_revision: RwSignal<u64, LocalStorage>,
    pub terminal: RwSignal<bool, LocalStorage>,
    pub notice: RwSignal<Option<String>, LocalStorage>,
}

/// Sidebar visibility, responsive presentation, accordion selection, and keyboard navigation state.
pub(in crate::pages::workspace) struct SidebarChrome {
    pub open: RwSignal<bool, LocalStorage>,
    pub presentation: Signal<SidebarPresentation, LocalStorage>,
    pub width: Signal<f32, LocalStorage>,
    pub in_accordion: RwSignal<bool, LocalStorage>,
    pub accordion: RwSignal<AccordionSelection, LocalStorage>,
    pub region: RwSignal<Option<SidebarRegion>, LocalStorage>,
    pub cursor: RwSignal<Option<SidebarRow>, LocalStorage>,
    pub reveal_quick_access: RwSignal<bool, LocalStorage>,
    pub reveal_volumes: RwSignal<bool, LocalStorage>,
}

impl SidebarChrome {
    pub(in crate::pages::workspace) fn new(
        owner: &Owner,
        window_width: RwSignal<f32, LocalStorage>,
    ) -> Self {
        let open = RwSignal::new_local(true);
        let (presentation, width) = owner.with(|| sample_workspace_sidebar(open, window_width));
        Self {
            open,
            presentation,
            width,
            in_accordion: RwSignal::new_local(false),
            accordion: RwSignal::new_local(AccordionSelection::Auto),
            region: RwSignal::new_local(None),
            cursor: RwSignal::new_local(None),
            reveal_quick_access: RwSignal::new_local(false),
            reveal_volumes: RwSignal::new_local(false),
        }
    }
}

/// Reactive text-input models for the address bar, directory filter, and file-picker save field.
pub(in crate::pages::workspace) struct FilterInputs {
    pub address: RwSignal<String, LocalStorage>,
    pub filter: RwSignal<String, LocalStorage>,
    pub recursive_search: RwSignal<bool, LocalStorage>,
    pub filter_focused: RwSignal<bool, LocalStorage>,
    pub footer_filter_open: RwSignal<bool, LocalStorage>,
    pub filter_focus_request: RwSignal<Option<FilterFocusMode>, LocalStorage>,
    pub save_name: RwSignal<String, LocalStorage>,
}

impl FilterInputs {
    pub(in crate::pages::workspace) fn new(address: String, save_name: String) -> Self {
        Self {
            address: RwSignal::new_local(address),
            filter: RwSignal::new_local(String::new()),
            recursive_search: RwSignal::new_local(false),
            filter_focused: RwSignal::new_local(false),
            footer_filter_open: RwSignal::new_local(false),
            filter_focus_request: RwSignal::new_local(None),
            save_name: RwSignal::new_local(save_name),
        }
    }
}

/// DOM `NodeRef` handles, focus indicators, deferred focus frames, and list typeahead buffer.
pub(in crate::pages::workspace) struct FocusAndRefs {
    pub list: NodeRef,
    pub content: NodeRef,
    pub root: NodeRef,
    pub list_focused: Cell<bool>,
    pub list_focus_visible: RwSignal<bool, LocalStorage>,
    pub pending_focus: RefCell<Option<zgui::view::time::FrameHandle>>,
    pub typeahead: RefCell<TypeAhead>,
    pub save_input: NodeRef,
    pub settings: NodeRef,
    pub address: NodeRef,
    pub filter: NodeRef,
    pub scope_bar: NodeRef,
    pub tabs: NodeRef,
    pub quick_access: NodeRef,
    pub locations: NodeRef,
    pub volumes: NodeRef,
    pub sidebar_content: NodeRef,
    pub locations_region: NodeRef,
}

impl FocusAndRefs {
    pub(in crate::pages::workspace) fn new() -> Self {
        Self {
            list: NodeRef::new(),
            content: NodeRef::new(),
            root: NodeRef::new(),
            list_focused: Cell::new(false),
            list_focus_visible: RwSignal::new_local(false),
            pending_focus: RefCell::new(None),
            typeahead: RefCell::new(TypeAhead::default()),
            save_input: NodeRef::new(),
            settings: NodeRef::new(),
            address: NodeRef::new(),
            filter: NodeRef::new(),
            scope_bar: NodeRef::new(),
            tabs: NodeRef::new(),
            quick_access: NodeRef::new(),
            locations: NodeRef::new(),
            volumes: NodeRef::new(),
            sidebar_content: NodeRef::new(),
            locations_region: NodeRef::new(),
        }
    }

    pub(in crate::pages::workspace) fn clear_pending_focus(&self) {
        *self.pending_focus.borrow_mut() = None;
    }

    pub(in crate::pages::workspace) fn reset_typeahead(&self) {
        self.typeahead.borrow_mut().reset();
    }
}

pub(in crate::pages::workspace) const DEFAULT_WINDOW_WIDTH: f32 = gds::ui::window::INITIAL_WIDTH;
const DEFAULT_WINDOW_HEIGHT: f32 = gds::ui::window::INITIAL_HEIGHT;

pub(in crate::pages::workspace) fn resolve_initial_widths(
    reported_width: Option<f32>,
) -> (f32, f32) {
    let window_width = reported_width
        .filter(|width| width.is_finite() && *width > 0.0)
        .unwrap_or(DEFAULT_WINDOW_WIDTH);
    let sidebar_width = if gds::ui::window::WidthTier::from_width(window_width)
        == gds::ui::window::WidthTier::Micro
    {
        COLLAPSED_SIDEBAR_WIDTH
    } else {
        SIDEBAR_WIDTH
    };
    (window_width, (window_width - sidebar_width).max(1.0))
}

pub(in crate::pages::workspace) fn resolve_initial_height(reported_height: Option<f32>) -> f32 {
    reported_height
        .filter(|height| height.is_finite() && *height > 0.0)
        .unwrap_or(DEFAULT_WINDOW_HEIGHT)
}

pub(in crate::pages::workspace) fn should_notify_for_window_focus(
    has_window: bool,
    focused: bool,
) -> bool {
    has_window && !focused
}

pub(in crate::pages::workspace) fn sample_workspace_sidebar(
    sidebar: RwSignal<bool, LocalStorage>,
    window_width: RwSignal<f32, LocalStorage>,
) -> (
    Signal<SidebarPresentation, LocalStorage>,
    Signal<f32, LocalStorage>,
) {
    let sidebar_state = Signal::derive_local(move || {
        SidebarState::from_collapsed(
            !sidebar.get()
                || gds::ui::window::WidthTier::from_width(window_width.get())
                    == gds::ui::window::WidthTier::Micro,
        )
    });
    let presentation = use_sidebar_presentation(sidebar_state);
    let width = Signal::derive_local(move || presentation.get().width());
    (presentation, width)
}

pub(in crate::pages::workspace) fn observe_window_title(
    prefs: ReadSignal<preferences::Preferences, LocalStorage>,
    ready: impl Fn() -> bool + 'static,
    mut apply_title: impl FnMut(&str) + 'static,
) {
    let title_fx = RenderEffect::new(move |prev: Option<Option<String>>| {
        let _ = prefs.with(|p| p.language);
        let _ = Gds::current().i18n().language();
        if !ready() {
            return None;
        }
        let title = gds::i18n::text("app-title");
        if prev.flatten().as_deref() != Some(title.as_str()) {
            apply_title(&title);
        }
        Some(title)
    });
    on_cleanup_local(move || drop(title_fx));
}

pub(in crate::pages::workspace) fn local_memo<T: PartialEq + Clone + 'static>(
    compute: impl Fn() -> T + 'static,
) -> Signal<T, LocalStorage> {
    let owner = Owner::current();
    let owner_fx = owner.clone();
    let compute = Rc::new(compute);
    let compute_fx = Rc::clone(&compute);
    let slot: Rc<OnceCell<RwSignal<T, LocalStorage>>> = Rc::new(OnceCell::new());
    let slot_fx = Rc::clone(&slot);
    let fx = RenderEffect::new(move |_| {
        let next = compute_fx();
        if let Some(signal) = slot_fx.get() {
            if signal.with_untracked(|current| *current != next) {
                signal.set(next);
            }
        } else {
            let signal = match &owner_fx {
                Some(parent) => parent.with(|| RwSignal::new_local(next)),
                None => RwSignal::new_local(next),
            };
            let _ = slot_fx.set(signal);
        }
    });
    on_cleanup_local(move || drop(fx));
    let signal = *slot.get_or_init(|| match &owner {
        Some(parent) => parent.with(|| RwSignal::new_local(compute())),
        None => RwSignal::new_local(compute()),
    });
    Signal::from(signal.read_only())
}

/// Lazily constructs `widgets::settings::View` under the window's stable reactive `Owner`
/// so browser and file-picker windows avoid spawning Settings diagnostics until opened.
pub(in crate::pages::workspace) struct LazySettings {
    view: RefCell<Option<crate::widgets::settings::View>>,
    owner: Owner,
    preferences: preferences::Service,
    notice: RwSignal<Option<String>, LocalStorage>,
}

impl LazySettings {
    pub fn new(
        owner: Owner,
        preferences: preferences::Service,
        notice: RwSignal<Option<String>, LocalStorage>,
    ) -> Self {
        Self {
            view: RefCell::new(None),
            owner,
            preferences,
            notice,
        }
    }

    pub fn get(&self) -> crate::widgets::settings::View {
        if let Some(view) = self.view.borrow().clone() {
            return view;
        }
        let apply = self.preferences.clone();
        let notice = self.notice;
        let created = self.owner.with(|| {
            let _non_reactive = enter_non_reactive_zone();
            crate::widgets::settings::View::new(self.preferences.state(), move |preferences| {
                if let Err(error) = apply.update(preferences) {
                    notice.set(Some(error.to_string()));
                }
            })
        });
        let mut slot = self.view.borrow_mut();
        if let Some(existing) = slot.as_ref() {
            return existing.clone();
        }
        *slot = Some(created.clone());
        created
    }

    pub fn cycle_page(&self, backwards: bool) {
        self.get().cycle_page(backwards);
    }

    #[cfg(test)]
    pub fn is_initialized(&self) -> bool {
        self.view.borrow().is_some()
    }
}

impl Context {
    pub(in crate::pages::workspace) fn settings_view(&self) -> crate::widgets::settings::View {
        self.0.chrome.settings.get()
    }

    pub(in crate::pages::workspace) fn focus_content_after_mount(&self) {
        if self.pane_untracked() == Pane::Files
            && matches!(
                self.0.chrome.address_presentation.get_untracked(),
                AddressPresentation::Breadcrumbs
            )
            && self.0.focus.content.is_bound()
        {
            self.focus_content();
            return;
        }
        let weak = self.downgrade();
        let handle = self.0.services.owner.with(|| {
            request_frame(move |_| {
                if let Some(ctx) = weak.upgrade()
                    && ctx.pane_untracked() == Pane::Files
                    && matches!(
                        ctx.0.chrome.address_presentation.get_untracked(),
                        AddressPresentation::Breadcrumbs
                    )
                {
                    ctx.focus_content();
                }
            })
        });
        *self.0.focus.pending_focus.borrow_mut() = Some(handle);
    }

    pub(in crate::pages::workspace) fn focus_content(&self) {
        if self.0.focus.content.is_bound() {
            self.0.focus.content.focus();
        } else {
            self.0.focus.root.focus();
        }
    }

    /// Returns focus to the main file list after an async operation completes unless the user has
    /// moved into Settings/Help, a prompt/menu, address editing, filter input, save input, or the
    /// embedded terminal dock.
    pub(in crate::pages::workspace) fn restore_content_focus_if_idle(&self) {
        if self.pane_untracked() != Pane::Files {
            return;
        }
        if self.0.prompts.is_open_untracked() {
            return;
        }
        if !matches!(
            self.0.services.menus.surface.get_untracked(),
            Surface::Closed
        ) {
            return;
        }
        if !matches!(
            self.0.chrome.address_presentation.get_untracked(),
            AddressPresentation::Breadcrumbs
        ) {
            return;
        }
        if self
            .0
            .services
            .terminals
            .inner
            .rename_dialog
            .try_get_untracked()
            .flatten()
            .is_some()
        {
            return;
        }
        let focused = self.0.services.owner.with(|| {
            zgui::view::current_host().and_then(|host| host.focused().try_get_untracked().flatten())
        });
        if let Some(node) = focused {
            let dock_node = self.0.services.terminals.inner.dock_node;
            let in_other_surface = self.0.focus.address.contains(node)
                || self.0.focus.filter.contains(node)
                || self.0.focus.scope_bar.contains(node)
                || self.0.focus.save_input.contains(node)
                || dock_node.get_untracked() == Some(node)
                || dock_node.contains(node);
            if in_other_surface {
                return;
            }
        }
        self.focus_content();
    }

    pub(in crate::pages::workspace) fn focus_page_after_mount(&self) {
        if self.pane_untracked() == Pane::Files {
            self.focus_content_after_mount();
        } else {
            let node = self.0.focus.settings;
            let handle = self
                .0
                .services
                .owner
                .with(|| request_frame(move |_| node.focus()));
            *self.0.focus.pending_focus.borrow_mut() = Some(handle);
        }
    }

    pub(in crate::pages::workspace) fn pane(&self) -> Pane {
        self.0.chrome.pages.with(Pages::current)
    }

    pub(in crate::pages::workspace) fn pane_untracked(&self) -> Pane {
        self.0.chrome.pages.with_untracked(Pages::current)
    }

    pub(in crate::pages::workspace) fn show_files(&self) {
        self.0.chrome.pages.update(|pages| pages.open(Pane::Files));
        self.focus_content_after_mount();
    }

    pub(in crate::pages::workspace) fn back_page(&self) {
        self.0.chrome.pages.update(Pages::back);
        self.focus_page_after_mount();
    }

    pub(in crate::pages::workspace) fn sidebar_presentation(
        &self,
    ) -> Signal<SidebarPresentation, LocalStorage> {
        self.0.sidebar.presentation
    }

    pub(in crate::pages::workspace) fn sidebar_width(&self) -> Signal<f32, LocalStorage> {
        self.0.sidebar.width
    }

    pub(crate) fn report_notice(&self, notice: impl Into<String>) {
        self.0.chrome.notice.set(Some(notice.into()));
    }

    pub(in crate::pages::workspace) fn report_success(&self, message: impl Into<String>) {
        self.report_to_window(Report::new(Level::Success, message));
    }

    pub(in crate::pages::workspace) fn report_info(&self, message: impl Into<String>) {
        self.report_to_window(Report::new(Level::Info, message));
    }

    pub(in crate::pages::workspace) fn report_warning(&self, message: impl Into<String>) {
        self.report_to_window(Report::new(Level::Warning, message));
    }

    fn report_to_window(&self, report: Report) {
        if let (Some(window), Some(app)) = (&self.0.services.window, Gds::try_current()) {
            app.ui().notifications().report_in(window, report);
        }
    }

    pub(in crate::pages::workspace) fn should_notify_background_untracked(&self) -> bool {
        let has_window = self.0.services.window.is_some();
        let focused = self
            .0
            .services
            .window
            .as_ref()
            .is_some_and(|window| window.focused().get_untracked());
        should_notify_for_window_focus(has_window, focused)
    }

    pub(in crate::pages::workspace) fn notify_if_unfocused(
        &self,
        id: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
        urgent: bool,
    ) {
        if !self.should_notify_background_untracked() {
            return;
        }
        gds::service::desktop::notify_background(
            &self.scope(),
            gds::service::desktop::DesktopNotification {
                id: id.into(),
                title: title.into(),
                body: body.into(),
                urgency: if urgent {
                    gds::service::desktop::NotificationUrgency::High
                } else {
                    gds::service::desktop::NotificationUrgency::Normal
                },
            },
        );
    }
}
