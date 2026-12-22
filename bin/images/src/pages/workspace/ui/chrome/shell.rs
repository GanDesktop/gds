//! Top-level workspace frame, drop target wiring, footer controls, and modal dialogs.

use gds::ui::{
    FrameFooterProps, FrameProps, FrameToolbarProps, FrameWorkspaceProps, IconButtonProps,
    IconName, SeparatorOrientation, SeparatorProps,
    about::{AboutDialogProps, Application},
    dialog::{ConfirmDialogProps, DialogDecision},
    drag::{self, ExternalFileDrop, FileDropOptions, FileDropTarget},
    notifications::NotificationHostProps,
    settings::SettingsFooterProps,
    sidebar::{SidebarState, use_sidebar_presentation, use_sidebar_presentation_widths},
    window::WidthTier,
};
use zgui::{component, reactive::UnsyncCallback, view, vocab::Role};

use crate::widgets::help::ImagesHelpProps;

use super::{
    super::{
        canvas::CanvasViewProps,
        commands::Command,
        inspector::{self, InspectorPanelProps},
        *,
    },
    dialogs::{ExportDialogProps, ResizeDialogProps},
    filmstrip::FilmstripProps,
    metadata_dialog::MetadataDialogProps,
    overlays::{CropActionBarProps, TextAnnotationEditorProps},
    styles::WORKSPACE_CSS,
    toolbar::{AppMenuProps, WorkspaceToolbarProps, button},
};

pub(super) enum DropTarget {
    File(PathBuf),
    Directory(PathBuf),
}

pub(super) fn select_drop_target(paths: Vec<PathBuf>) -> Option<DropTarget> {
    for path in paths {
        if path.is_dir() {
            return Some(DropTarget::Directory(path));
        }
        if gds::service::image::source::Format::from_path(&path).is_some() {
            return Some(DropTarget::File(path));
        }
    }
    None
}

#[component]
fn WorkspaceBody(page: Page) -> impl IntoView {
    let w = page.window();
    let prefs = w.prefs.state();
    let right = use_sidebar_presentation_widths(
        Signal::derive_local(move || {
            SidebarState::from_collapsed(
                !page.inspector_available() || !prefs.with(|s| s.inspector_open),
            )
        }),
        inspector::WIDTH,
        0.,
    );
    let visible = Memo::new(move |_| right.get().width() > 0.);
    let drops = drag::file_drop_target_attrs(FileDropTarget {
        active: Signal::stored_local(false),
        options: FileDropOptions::copy_only(),
        evaluate: Some(Rc::new(move |_| {
            if !page.window().busy.get_untracked() {
                drag::FileDropBehavior::Accept
            } else {
                drag::FileDropBehavior::Reject
            }
        })),
        on_hover_change: None,
        on_reject: None,
        on_drop: Some(UnsyncCallback::new(move |drop: ExternalFileDrop| {
            let paths = drop.paths;
            let handle = drop.handle;
            page.background(
                "Inspect dropped paths",
                move || Ok(select_drop_target(paths)),
                move |result| {
                    if page.window().busy.get_untracked() {
                        if let Some(h) = handle {
                            h.reject();
                        }
                        return;
                    }
                    match result {
                        Ok(Some(DropTarget::File(path))) => {
                            page.open_path(path);
                            if let Some(h) = handle {
                                h.complete();
                            }
                        }
                        Ok(Some(DropTarget::Directory(dir))) => {
                            page.open_directory(dir);
                            if let Some(h) = handle {
                                h.complete();
                            }
                        }
                        Ok(None) | Err(_) => {
                            if let Some(h) = handle {
                                h.reject();
                            }
                        }
                    }
                },
            );
        })),
    });
    let inline_edit = w.inline_edit;
    let has_doc = Memo::new(move |_| {
        page.window().version.track();
        page.read(|s| s.doc.is_some())
    });
    let text_editor = move || match inline_edit.get() {
        InlineEdit::Text { value, node } => AnyView::new(view! {
            TextAnnotationEditor(page = page, value = value, node = node)
        }),
        InlineEdit::None | InlineEdit::Rename { .. } => AnyView::new(()),
    };
    view! {
        row(class = "images-body", {..drops}) {
            column(class = "images-center") {
                CanvasView(page = page) {}
                {move || has_doc.get().then(|| canvas::external_file_banner(page))}
                {text_editor}
                CropActionBar(page = page) {}
            }
            box(
                class = "images-inspector-slot",
                style:width = move || Some(format!("{}px", right.get().width())),
            ) {
                {move || visible.get().then(|| view! { InspectorPanel(page = page) }.into_view())}
            }
        }
    }
}

#[component]
pub(in crate::pages::workspace::ui) fn WorkspaceView(page: Page) -> impl IntoView {
    use Command::*;
    let w = page.window();
    let subpage = w.subpage;
    zgui::view::install_stylesheet("gds-images", WORKSPACE_CSS);
    let prefs = w.prefs.state();
    let expanded = Signal::derive_local(move || prefs.with(|s| s.filmstrip_open));
    let screen = try_use_window();
    let is_micro = Signal::derive_local(move || {
        screen.as_ref().is_some_and(|win| {
            let width = win.size().get().width.0;
            width > 0.0 && WidthTier::from_width(width) == WidthTier::Micro
        })
    });
    let sidebar_presentation = use_sidebar_presentation(Signal::derive_local(move || {
        let current = subpage.get();
        let force_collapsed = is_micro.get()
            || current == Subpage::Help
            || (!current.is_settings() && !page.filmstrip_available());
        SidebarState::from_collapsed(force_collapsed || !expanded.get())
    }));
    let sidebar_width = Signal::derive_local(move || sidebar_presentation.get().width());
    let settings_page = crate::widgets::settings::View::new(w.prefs.clone());
    let navigation = settings_page.clone();
    let sidebar = AnyView::new(move || match subpage.get() {
        Subpage::Settings => navigation.navigation(sidebar_presentation),
        Subpage::Help => AnyView::new(()),
        Subpage::None => {
            AnyView::new(view! { Filmstrip(page = page, presentation = sidebar_presentation) })
        }
    });
    let leading = AnyView::new(move || {
        if subpage.get().is_open() {
            AnyView::new(view! {
                IconButton(
                    icon = IconName::ArrowLeft,
                    label = Signal::derive_local(|| gds::i18n::text("action-back")),
                    shortcut = gds::ui::Shortcut::parse("Escape"),
                    on:click = move |_| subpage.set(Subpage::None),
                )
            })
        } else {
            AnyView::new(view! { AppMenu(page = page) })
        }
    });
    let toolbar = AnyView::new(view! { WorkspaceToolbar(page = page, micro = is_micro) });
    let version = w.version;
    let show_controls = Memo::new(move |_| {
        version.track();
        !subpage.get().is_open() && page.read(|s| s.doc.is_some())
    });
    let controls = AnyView::new(move || {
        if !show_controls.get() {
            return AnyView::new(());
        }
        let zoom = move || {
            page.window().paint.track();
            format!("{:.0}%", page.read(|s| s.transform.scale) * 100.)
        };
        AnyView::new(view! {
            row(class = "images-tools") {
                {button(page, ZoomOut)}
                text(class = "images-zoom") {{zoom}}
                {button(page, ZoomIn)}
                Separator(
                    orientation = SeparatorOrientation::Vertical,
                    class = "images-footer-separator",
                ) {}
                {button(page, Fit)}
                {button(page, Actual)}
                {button(page, Width)}
                {button(page, Height)}
            }
        })
    });
    let facts = move || {
        page.window().version.track();
        if subpage.get().is_open() {
            return String::new();
        }
        page.read(|s| {
            let Some(doc) = &s.doc else {
                return String::new();
            };
            let (width, height) = doc.output_dimensions();
            let size = s
                .metadata
                .as_ref()
                .and_then(|m| m.bundle.technical.file_bytes)
                .map(|bytes| format!(" · {}", crate::shared::format::format_byte_size(bytes)))
                .unwrap_or_default();
            format!("{} · {width} × {height} px{size}", doc.format().label())
        })
    };
    let position = move || {
        page.window().catalog_version.track();
        if subpage.get().is_open() {
            return String::new();
        }
        page.read(|s| {
            s.catalog
                .position_display()
                .map(|(n, total)| format!("{n} / {total}"))
                .unwrap_or_default()
        })
    };
    let sidebar_status = AnyView::new(view! { text(class = "images-position") {{position}} });
    let footer = AnyView::new(view! {
        row(class = "images-footer") {
            {move || match subpage.get() {
                Subpage::Settings => AnyView::new(view! {
                    SettingsFooter(label = Signal::derive_local(|| gds::i18n::text("settings-auto-apply")))
                }),
                Subpage::Help => AnyView::new(()),
                Subpage::None => AnyView::new(view! {
                    text(
                        class = "images-muted",
                        a11y:role = Role::Label,
                        a11y:label = facts,
                    ) {{facts}}
                }),
            }}
        }
    });
    let confirm_open = w.confirm.open_signal();
    let confirm_kind = w.confirm.kind_signal();
    let confirm_generation = w.confirm.generation_signal();
    let about = w.about;
    let confirm_title = Signal::derive_local(move || match confirm_kind.get() {
        ConfirmKind::Trash(_) => gds::i18n::text("action-trash"),
        ConfirmKind::DiscardSwitch | ConfirmKind::DiscardQuit => {
            gds::i18n::text("dialog-discard-title")
        }
    });
    let confirm_description = Signal::derive_local(move || match confirm_kind.get() {
        ConfirmKind::Trash(path) => path.display().to_string(),
        ConfirmKind::DiscardSwitch => gds::i18n::text("dialog-discard-changes"),
        ConfirmKind::DiscardQuit => gds::i18n::text("dialog-discard-quit-changes"),
    });
    let confirm_label = Signal::derive_local(move || match confirm_kind.get() {
        ConfirmKind::Trash(_) => gds::i18n::text("action-trash"),
        ConfirmKind::DiscardSwitch | ConfirmKind::DiscardQuit => {
            gds::i18n::text("dialog-discard-confirm")
        }
    });
    let cancel_label = Signal::derive_local(move || match confirm_kind.get() {
        ConfirmKind::Trash(_) => gds::i18n::text("dialog-trash-cancel"),
        ConfirmKind::DiscardSwitch | ConfirmKind::DiscardQuit => {
            gds::i18n::text("dialog-discard-cancel")
        }
    });
    let decide = UnsyncCallback::new(move |decision| {
        let pending = page.window().confirm.take_pending();
        if decision == DialogDecision::Confirm
            && let Some(prompt) = pending
        {
            page.proceed(prompt.action);
        }
        page.focus();
    });
    let root = NodeRef::new();
    let initial = RenderEffect::new(move |previous: Option<(bool, Subpage)>| {
        let route = (root.get().is_some(), subpage.get());
        if route.0 && !route.1.is_open() && Some(route) != previous {
            root.focus();
        }
        route
    });
    on_cleanup_local(move || drop(initial));
    view! {
        NotificationHost {
            Frame(sidebar_width = sidebar_width) {
                column(
                    node_ref = root,
                    tabindex = Focus::Programmatic,
                    class = "images-root",
                    on:key_down = move |event| page.key(event),
                ) {
                    FrameToolbar(menu = leading, controls = toolbar)
                    FrameWorkspace(sidebar = sidebar) {
                        {move || match subpage.get() {
                            Subpage::Settings => settings_page.content(),
                            Subpage::Help => AnyView::new(view! { ImagesHelp() }),
                            Subpage::None => AnyView::new(view! { WorkspaceBody(page = page) }),
                        }}
                    }
                    FrameFooter(sidebar_status = sidebar_status, status = footer, controls = controls)
                }
            }
            ConfirmDialog(
                open = confirm_open,
                generation = confirm_generation,
                description = confirm_description,
                title = confirm_title,
                confirm_label = confirm_label,
                cancel_label = cancel_label,
                destructive = true,
                on_decision = decide,
            )
            ResizeDialog(page = page)
            ExportDialog(page = page)
            MetadataDialog(page = page)
            AboutDialog(open = about, application = Application::cargo("gds-images"))
        }
    }
}
