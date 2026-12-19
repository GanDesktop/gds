//! State and task ownership shared by the image window's reactive surfaces.
mod canvas;
mod chrome;
mod commands;
mod inspector;
mod playback;
mod workflows;

use gds::{
    app::Gds,
    i18n::text_untracked as text,
    service::{
        image::source::{FileStamp, MemoryOrigin, Origin},
        task_manager::Scope,
    },
    ui::{file_inspection::Cache, keytips::KeytipHostProps, notifications},
};
use std::{
    cell::{Cell, RefCell},
    future::Future,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};
use tokio_util::sync::CancellationToken;
use zgui::{
    prelude::*,
    reactive::{Owner, RenderEffect},
};
use zgui_ui_primitives::Binding;

use super::{CaptureWorkflow, LaunchMode};
use crate::{
    entities::{
        catalog::CatalogState,
        document::{AnnotationItem, DocumentState, PreparedPayload},
        metadata::MetadataState,
        preferences,
    },
    features::edit_canvas::{ActiveInteraction, EditHistory, ToolFsm},
    shared::{
        clipboard::ClipboardOfferKind,
        geometry::{Point2, Size2, ViewportTransform},
    },
};

#[derive(Default)]
struct State {
    doc: Option<DocumentState>,
    metadata: Option<MetadataState>,
    catalog: CatalogState,
    tool: ToolFsm,
    history: EditHistory,
    transform: ViewportTransform,
    pan: Option<Point2>,
    frame: Option<PreparedPayload>,
    preview_objects: Option<Arc<[AnnotationItem]>>,
    gesture: u64,
    compositor: Option<canvas::Compositor>,
}

impl State {
    /// Clears document-scoped state while preserving the active tool, tool settings, and catalog.
    fn clear_document(&mut self) {
        self.doc = None;
        self.metadata = None;
        self.tool.selection.clear();
        self.tool.staged_crop = None;
        self.tool.next_number_override = None;
        self.tool.interaction = ActiveInteraction::Idle;
        self.history.clear();
        self.transform = ViewportTransform::default();
        self.pan = None;
        self.frame = None;
        self.preview_objects = None;
        self.gesture += 1;
        self.compositor = None;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ActivePopover {
    #[default]
    None,
    AppMenu,
    ColorSelector,
    CustomSize(inspector::Dimension),
}

#[derive(Clone, Copy, Default)]
pub(super) enum InlineEdit {
    #[default]
    None,
    Rename {
        value: RwSignal<String, LocalStorage>,
        node: NodeRef,
    },
    Text {
        value: RwSignal<String, LocalStorage>,
        node: NodeRef,
    },
}

pub(super) enum Pending {
    Open {
        origin: Origin,
        catalog: Option<CatalogState>,
    },
    Trash(PathBuf),
    Quit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Subpage {
    #[default]
    None,
    Settings,
    Help,
}

impl Subpage {
    pub(super) const fn is_open(self) -> bool {
        !matches!(self, Self::None)
    }

    pub(super) const fn is_settings(self) -> bool {
        matches!(self, Self::Settings)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum ConfirmKind {
    #[default]
    DiscardSwitch,
    DiscardQuit,
    Trash(PathBuf),
}

pub(super) struct ConfirmPrompt {
    pub(super) kind: ConfirmKind,
    pub(super) action: Pending,
}

pub(super) struct ConfirmState {
    open: RwSignal<bool, LocalStorage>,
    kind: RwSignal<ConfirmKind, LocalStorage>,
    generation: RwSignal<u64, LocalStorage>,
    pending: RefCell<Option<ConfirmPrompt>>,
}

impl ConfirmState {
    pub(super) fn new() -> Self {
        Self {
            open: RwSignal::new_local(false),
            kind: RwSignal::new_local(ConfirmKind::default()),
            generation: RwSignal::new_local(0),
            pending: RefCell::default(),
        }
    }

    pub(super) fn open_signal(&self) -> RwSignal<bool, LocalStorage> {
        self.open
    }

    pub(super) fn kind_signal(&self) -> RwSignal<ConfirmKind, LocalStorage> {
        self.kind
    }

    pub(super) fn generation_signal(&self) -> RwSignal<u64, LocalStorage> {
        self.generation
    }

    pub(super) fn is_open_untracked(&self) -> bool {
        self.open.get_untracked()
    }

    pub(super) fn show(&self, prompt: ConfirmPrompt) {
        self.kind.set(prompt.kind.clone());
        *self.pending.borrow_mut() = Some(prompt);
        self.generation.update(|g| *g += 1);
        self.open.set(true);
    }

    pub(super) fn take_pending(&self) -> Option<ConfirmPrompt> {
        self.pending.borrow_mut().take()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum ClipboardBannerState {
    #[default]
    Idle,
    Probing,
    Offered(ClipboardOfferKind),
    Dismissed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum RenderSchedule {
    #[default]
    Idle,
    Running,
    RunningQueued,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum LoadState {
    #[default]
    Idle,
    Local,
    Memory,
}

impl LoadState {
    pub(super) const fn is_loading(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

pub(super) struct DialogToggleState {
    open: RwSignal<bool, LocalStorage>,
    generation: RwSignal<u64, LocalStorage>,
}

impl DialogToggleState {
    pub(super) fn new() -> Self {
        Self {
            open: RwSignal::new_local(false),
            generation: RwSignal::new_local(0),
        }
    }

    pub(super) fn open_signal(&self) -> RwSignal<bool, LocalStorage> {
        self.open
    }

    pub(super) fn generation_signal(&self) -> RwSignal<u64, LocalStorage> {
        self.generation
    }

    pub(super) fn is_open_untracked(&self) -> bool {
        self.open.get_untracked()
    }

    pub(super) fn show(&self) {
        self.generation.update(|g| *g += 1);
        self.open.set(true);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum ExternalFileNotice {
    #[default]
    None,
    Modified {
        stamp: FileStamp,
    },
    Deleted,
}

struct ActiveDirectoryWatch {
    dir: PathBuf,
    active_file: Option<PathBuf>,
    owner: gds::service::task_manager::Owner,
    generation: u64,
}

#[derive(Clone)]
pub(super) struct CachedExport {
    pub(super) epoch: u64,
    pub(super) edit_revision: u64,
    pub(super) strip_privacy_on_save: bool,
    pub(super) edits: Option<gds::service::image::metadata::EditableFields>,
    pub(super) options: crate::features::export::ExportOptions,
    pub(super) bytes: Arc<[u8]>,
    pub(super) rgba: Arc<image::RgbaImage>,
}

struct Workspace {
    owner: Owner,
    scope: Scope,
    cache: Cache,
    workflow: CaptureWorkflow,
    prefs: preferences::Service,
    state: RefCell<State>,
    version: RwSignal<u64>,
    catalog_version: RwSignal<u64>,
    paint: RwSignal<u64>,
    overlay: RwSignal<u64>,
    subpage: RwSignal<Subpage, LocalStorage>,
    window_handle: Option<WindowHandle>,
    about: RwSignal<bool, LocalStorage>,
    confirm: ConfirmState,
    resize_dialog: DialogToggleState,
    export_dialog: DialogToggleState,
    metadata_dialog: DialogToggleState,
    export_attach_on_save: Cell<bool>,
    export_picker_active: Cell<bool>,
    active_popover: RwSignal<ActivePopover, LocalStorage>,
    inline_edit: RwSignal<InlineEdit, LocalStorage>,
    inline_value: RwSignal<String, LocalStorage>,
    custom_sizes: RwSignal<inspector::CustomSizes, LocalStorage>,
    fonts: RwSignal<Vec<gds::ui::field::SearchOption>, LocalStorage>,
    viewport: NodeRef,
    pointer: RwSignal<Option<Point2>, LocalStorage>,
    size: Cell<Size2>,
    load_state: RwSignal<LoadState, LocalStorage>,
    busy: RwSignal<bool, LocalStorage>,
    epoch: Cell<u64>,
    cancel: RefCell<CancellationToken>,
    render_schedule: Cell<RenderSchedule>,
    clipboard: RefCell<ClipboardBannerState>,
    external_notice: RwSignal<ExternalFileNotice, LocalStorage>,
    dismissed_external_notice: RefCell<Option<ExternalFileNotice>>,
    directory_watch: RefCell<Option<ActiveDirectoryWatch>>,
    playback: playback::PlaybackState,
    watch_generation: Cell<u64>,
    deferred_watch_rescan: Cell<bool>,
}

impl Workspace {
    fn new(
        owner: Owner,
        scope: Scope,
        cache: Cache,
        workflow: CaptureWorkflow,
        prefs: preferences::Service,
        initial_size: Size2,
        initial_fonts: Vec<gds::ui::field::SearchOption>,
    ) -> Self {
        let cancel = scope.token().child_token();
        Self {
            owner,
            scope,
            cache,
            workflow,
            prefs,
            state: RefCell::default(),
            version: RwSignal::new(0),
            catalog_version: RwSignal::new(0),
            paint: RwSignal::new(0),
            overlay: RwSignal::new(0),
            subpage: RwSignal::new_local(Subpage::None),
            window_handle: try_use_window(),
            about: RwSignal::new_local(false),
            confirm: ConfirmState::new(),
            resize_dialog: DialogToggleState::new(),
            export_dialog: DialogToggleState::new(),
            metadata_dialog: DialogToggleState::new(),
            export_attach_on_save: Cell::new(false),
            export_picker_active: Cell::new(false),
            active_popover: RwSignal::new_local(ActivePopover::default()),
            inline_edit: RwSignal::new_local(InlineEdit::default()),
            inline_value: RwSignal::new_local(String::new()),
            custom_sizes: RwSignal::new_local(inspector::CustomSizes::default()),
            fonts: RwSignal::new_local(initial_fonts),
            viewport: NodeRef::new(),
            pointer: RwSignal::new_local(None),
            size: Cell::new(initial_size),
            load_state: RwSignal::new_local(LoadState::Idle),
            busy: RwSignal::new_local(false),
            epoch: Cell::new(0),
            cancel: RefCell::new(cancel),
            render_schedule: Cell::new(RenderSchedule::Idle),
            clipboard: RefCell::new(ClipboardBannerState::Idle),
            external_notice: RwSignal::new_local(ExternalFileNotice::None),
            dismissed_external_notice: RefCell::new(None),
            directory_watch: RefCell::new(None),
            playback: playback::PlaybackState::new(),
            watch_generation: Cell::new(0),
            deferred_watch_rescan: Cell::new(false),
        }
    }
}

#[derive(Clone, Copy)]
struct Page(StoredValue<Rc<Workspace>, LocalStorage>);

impl Page {
    fn window(self) -> Rc<Workspace> {
        self.0.get_value()
    }

    fn read<T>(self, f: impl FnOnce(&State) -> T) -> T {
        f(&self.window().state.borrow())
    }

    fn change<T>(self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut self.window().state.borrow_mut())
    }

    fn changed(self) {
        self.window().version.update(|v| *v += 1);
    }

    fn repaint(self) {
        self.window().paint.update(|v| *v += 1);
    }

    fn catalog_changed(self) {
        self.window().catalog_version.update(|v| *v += 1);
    }

    fn error(self, error: impl std::fmt::Display) {
        notifications::error(error.to_string());
    }

    fn notice(self, msg: String) {
        notifications::success(msg);
    }

    fn dirty(self) -> bool {
        self.read(|s| {
            s.doc.as_ref().is_some_and(DocumentState::is_dirty)
                || s.metadata.as_ref().is_some_and(MetadataState::is_dirty)
        })
    }

    fn is_clipboard_document(self) -> bool {
        self.read(|s| {
            s.doc.as_ref().is_some_and(|doc| {
                matches!(
                    doc.decoded.origin,
                    Origin::Memory {
                        kind: MemoryOrigin::Clipboard,
                        ..
                    }
                )
            })
        })
    }

    fn should_confirm_quit(self) -> bool {
        self.dirty()
            && (!self.is_clipboard_document()
                || self
                    .window()
                    .prefs
                    .state()
                    .with_untracked(|prefs| prefs.confirm_discard_clipboard_on_exit))
    }

    fn popover_binding(self, slot: ActivePopover) -> Binding<bool> {
        let active = self.window().active_popover;
        Binding::controlled(
            Signal::derive_local(move || active.get() == slot),
            move |open| {
                if open {
                    active.set(slot);
                } else if active.get_untracked() == slot {
                    active.set(ActivePopover::None);
                }
            },
        )
    }

    fn dismiss_popovers(self) {
        let active = self.window().active_popover;
        if active.get_untracked() != ActivePopover::None {
            active.set(ActivePopover::None);
        }
        gds::ui::dialog::dismiss_transients();
    }

    fn open_rename(self, initial: String) {
        self.dismiss_popovers();
        let w = self.window();
        w.inline_value.set(initial);
        w.inline_edit.set(InlineEdit::Rename {
            value: w.inline_value,
            node: NodeRef::new(),
        });
    }

    fn close_rename(self) {
        let w = self.window();
        if matches!(w.inline_edit.get_untracked(), InlineEdit::Rename { .. }) {
            w.inline_edit.set(InlineEdit::None);
        }
    }

    fn is_renaming(self) -> bool {
        matches!(
            self.window().inline_edit.get_untracked(),
            InlineEdit::Rename { .. }
        )
    }

    fn rename_editor(self) -> Option<(RwSignal<String, LocalStorage>, NodeRef)> {
        match self.window().inline_edit.get_untracked() {
            InlineEdit::Rename { value, node } => Some((value, node)),
            InlineEdit::None | InlineEdit::Text { .. } => None,
        }
    }

    fn open_text_editor(self, initial: String) {
        self.dismiss_popovers();
        let w = self.window();
        w.inline_value.set(initial);
        w.inline_edit.set(InlineEdit::Text {
            value: w.inline_value,
            node: NodeRef::new(),
        });
    }

    fn close_text_editor(self) {
        let w = self.window();
        if matches!(w.inline_edit.get_untracked(), InlineEdit::Text { .. }) {
            w.inline_edit.set(InlineEdit::None);
        }
    }

    fn text_editor_value(self) -> Option<String> {
        match self.window().inline_edit.get_untracked() {
            InlineEdit::Text { value, .. } => Some(value.get_untracked()),
            InlineEdit::None | InlineEdit::Rename { .. } => None,
        }
    }

    fn text_editor_node(self) -> Option<NodeRef> {
        match self.window().inline_edit.get_untracked() {
            InlineEdit::Text { node, .. } => Some(node),
            InlineEdit::None | InlineEdit::Rename { .. } => None,
        }
    }

    fn close_inline_edit(self) {
        let w = self.window();
        if !matches!(w.inline_edit.get_untracked(), InlineEdit::None) {
            w.inline_edit.set(InlineEdit::None);
        }
    }

    fn clear_external_notice(self) {
        let w = self.window();
        *w.dismissed_external_notice.borrow_mut() = None;
        if w.external_notice.get_untracked() != ExternalFileNotice::None {
            w.external_notice.set(ExternalFileNotice::None);
        }
    }

    fn dismiss_external_notice(self) {
        let w = self.window();
        let current = w.external_notice.get_untracked();
        if current != ExternalFileNotice::None {
            *w.dismissed_external_notice.borrow_mut() = Some(current);
        }
        w.external_notice.set(ExternalFileNotice::None);
    }

    fn is_clipboard_dismissed(self) -> bool {
        matches!(
            *self.window().clipboard.borrow(),
            ClipboardBannerState::Dismissed
        )
    }

    fn spawn_blocking<T: Send + 'static>(
        self,
        name: &'static str,
        job: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    ) -> impl Future<Output = anyhow::Result<T>> {
        let fonts = Gds::try_current()
            .map(|app| app.fonts())
            .unwrap_or_default();
        let task = self
            .window()
            .scope
            .spawn_blocking_named(name, move || fonts.scope(job));
        async move {
            task.await
                .map_err(anyhow::Error::from)
                .and_then(std::convert::identity)
        }
    }

    fn background<T: Send + 'static>(
        self,
        name: &'static str,
        job: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(anyhow::Result<T>) + 'static,
    ) {
        let work = self.spawn_blocking(name, job);
        self.local(async move {
            done(work.await);
        });
    }

    fn local(self, work: impl Future<Output = ()> + 'static) {
        let window = self.window();
        let cancel = window.scope.token();
        window.owner.with(|| {
            zgui::task::spawn_local(async move {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => {}
                    () = work => {}
                }
            });
        });
    }

    fn fit(self) {
        let size = self.window().size.get();
        self.change(|s| {
            if let Some(doc) = &s.doc {
                let (w, h) = doc.output_dimensions();
                s.transform
                    .recenter_if_fitted(size, Size2::new(w as f32, h as f32));
            }
        });
        self.repaint();
    }

    pub(super) fn is_loading(self) -> bool {
        self.window().load_state.get().is_loading()
    }

    pub(super) fn is_loading_untracked(self) -> bool {
        self.window().load_state.get_untracked().is_loading()
    }

    pub(super) fn filmstrip_available(self) -> bool {
        let w = self.window();
        w.version.track();
        match w.load_state.get() {
            LoadState::Local => true,
            LoadState::Idle | LoadState::Memory => self.read(|s| {
                s.doc
                    .as_ref()
                    .is_some_and(|d| d.decoded.origin.path().is_some())
            }),
        }
    }

    pub(super) fn inspector_available(self) -> bool {
        let w = self.window();
        w.version.track();
        w.load_state.get().is_loading() || self.read(|s| s.doc.is_some())
    }

    fn request(self, action: Pending) {
        if self.window().busy.get_untracked() {
            return;
        }
        self.flush_text();
        let kind = match &action {
            Pending::Trash(path) => Some(ConfirmKind::Trash(path.clone())),
            Pending::Open { .. } => self.dirty().then_some(ConfirmKind::DiscardSwitch),
            Pending::Quit => self
                .should_confirm_quit()
                .then_some(ConfirmKind::DiscardQuit),
        };
        if let Some(kind) = kind {
            self.open_confirm(ConfirmPrompt { kind, action });
        } else {
            self.proceed(action);
        }
    }

    fn prepare_modal_dialog(self, require_editable: bool) -> bool {
        if self.window().busy.get_untracked() || self.is_loading_untracked() {
            return false;
        }
        let allowed = self.read(|s| {
            s.doc
                .as_ref()
                .is_some_and(|doc| !require_editable || doc.supports_editing())
        });
        if !allowed {
            return false;
        }
        self.dismiss_popovers();
        self.flush_text();
        self.cancel_gesture();
        self.close_rename();
        true
    }

    pub(super) fn open_resize_dialog(self) {
        if self.prepare_modal_dialog(true) {
            self.window().resize_dialog.show();
        }
    }

    pub(super) fn open_export_dialog(self, attach_on_save: bool) {
        if self.prepare_modal_dialog(false) {
            self.pause_playback();
            let w = self.window();
            w.export_attach_on_save.set(attach_on_save);
            w.export_dialog.show();
        }
    }

    pub(super) fn open_metadata_dialog(self) {
        if self.prepare_modal_dialog(false) {
            self.pause_playback();
            self.window().metadata_dialog.show();
        }
    }

    pub(super) fn apply_metadata_edit(
        self,
        fields: gds::service::image::metadata::EditableFields,
        tags: Vec<String>,
    ) {
        let changed = self.change(|s| {
            let Some(meta) = s.metadata.as_mut() else {
                return false;
            };
            crate::features::metadata_edit::apply_metadata_draft(meta, fields, tags)
        });
        if changed {
            self.changed();
            notifications::info(text("toast-metadata-draft-updated"));
        }
    }

    pub(super) fn apply_resize_dimensions(self, target_w: u32, target_h: u32) {
        self.flush_text();
        self.cancel_gesture();
        let changed = self.change(|s| {
            let Some(doc) = s.doc.as_mut() else {
                return false;
            };
            if !doc.supports_editing() {
                return false;
            }
            s.tool.apply_resize(target_w, target_h, doc, &mut s.history)
        });
        if changed {
            self.fit();
            self.changed();
            self.render();
        }
    }

    pub(super) fn toggle_fullscreen(self) {
        if let Some(win) = self.window().window_handle.as_ref() {
            let next = if win.fullscreen().get_untracked().is_some() {
                None
            } else {
                Some(FullscreenMode::Borderless)
            };
            win.set_fullscreen(next);
        }
    }

    pub(super) fn exit_fullscreen(self) -> bool {
        if let Some(win) = self.window().window_handle.as_ref()
            && win.fullscreen().get_untracked().is_some()
        {
            win.set_fullscreen(None);
            return true;
        }
        false
    }

    fn open_confirm(self, prompt: ConfirmPrompt) {
        self.pause_playback();
        self.dismiss_popovers();
        self.window().confirm.show(prompt);
    }

    fn proceed(self, action: Pending) {
        match action {
            Pending::Open { origin, catalog } => self.load_with_catalog(origin, catalog),
            Pending::Trash(path) => self.trash(path),
            Pending::Quit => Gds::current().tasks().request_quit(),
        }
    }

    fn focus(self) {
        self.window().viewport.focus();
    }
}

pub fn mount(
    mode: LaunchMode,
    workflow: CaptureWorkflow,
    is_capture: bool,
    prefs: preferences::Service,
) -> AnyView {
    let scope = Gds::current().tasks().owner_scope("Images workspace");
    let cache = Cache::with_scope(scope.clone(), Default::default());
    let p = Page(StoredValue::new_local(Rc::new(Workspace::new(
        Owner::current().expect("window owner"),
        scope.clone(),
        cache,
        workflow,
        prefs.clone(),
        Size2::new(1., 1.),
        vec![gds::ui::field::SearchOption::new(
            "sans-serif",
            text("annotation-font-default"),
        )],
    ))));
    p.background(
        "Load annotation font families",
        || {
            gds::service::fonts::SystemFonts::with_current(|fonts| fonts.svg());
            Ok(gds::appearance::typography::installed_families())
        },
        move |result| match result {
            Ok(families) => p.window().fonts.update(|options| {
                options.extend(
                    families
                        .into_iter()
                        .filter(|f| f != "sans-serif")
                        .map(|f| gds::ui::field::SearchOption::new(f.clone(), f)),
                );
            }),
            Err(e) => p.error(e),
        },
    );
    let close = zgui::runtime::on_close_request(move || {
        if p.window().busy.get_untracked() {
            return CloseResponse::Veto;
        }
        p.flush_text();
        if p.should_confirm_quit() {
            p.request(Pending::Quit);
            CloseResponse::Veto
        } else {
            CloseResponse::Close
        }
    });
    let focus = try_use_window().map(|win| {
        win.on_focus_change(move |focused| {
            if focused {
                if p.read(|s| s.doc.is_none()) && !p.is_clipboard_dismissed() {
                    p.probe_clipboard();
                }
            } else {
                p.window().pointer.set(None);
                p.close_rename();
                p.dismiss_popovers();
                p.cancel_gesture();
                p.change(|s| s.history.break_coalesce());
            }
        })
    });
    let title_effect = try_use_window().map(|win| {
        let presented = win.presented();
        let version = p.window().version;
        RenderEffect::new(move |prev: Option<Option<String>>| {
            version.track();
            let _ = Gds::current().i18n().language();
            let _ = presented.get();
            if !win.is_open() {
                return None;
            }
            let base = gds::i18n::text(if is_capture {
                "app-capture-title"
            } else {
                "app-title"
            });
            let title = p.read(|s| {
                let Some(doc) = &s.doc else {
                    return base;
                };
                let name = doc.decoded.origin.display_name();
                let dirty =
                    doc.is_dirty() || s.metadata.as_ref().is_some_and(MetadataState::is_dirty);
                if dirty {
                    format!("{name} * — {base}")
                } else {
                    format!("{name} — {base}")
                }
            });
            if prev.flatten().as_deref() != Some(title.as_str()) {
                win.set_title(&title);
            }
            Some(title)
        })
    });
    let node = p.window().viewport;
    let size = node.observe_border_size();
    let resize = RenderEffect::new(move |_| {
        if let Some(sz) = size.get() {
            let scale = node.scale().max(0.01);
            let size = Size2::new(sz.width.0 / scale, sz.height.0 / scale);
            if size.width > 0. && size.height > 0. && p.window().size.replace(size) != size {
                let previous = p.read(|s| s.transform.scale);
                p.fit();
                if p.read(|s| {
                    s.transform.scale != previous
                        && s.doc
                            .as_ref()
                            .is_some_and(|d| d.format() == gds::service::image::source::Format::Svg)
                }) {
                    p.render();
                }
            }
        }
    });
    on_cleanup_local(move || drop((close, focus, resize, title_effect)));
    match mode {
        LaunchMode::OpenFile(path) => p.load(Origin::LocalFile { path, stamp: None }),
        LaunchMode::OpenDirectory(dir) => p.open_directory(dir),
        LaunchMode::Stdin(bytes) => p.load(Origin::Memory {
            kind: MemoryOrigin::Stdin,
            bytes,
            format_hint: None,
        }),
        LaunchMode::Clipboard => p.open_clipboard(),
        LaunchMode::EmptySmartState => p.probe_clipboard(),
    }
    use chrome::WorkspaceViewProps;
    AnyView::new(view! { KeytipHost { WorkspaceView(page = p) } })
}
