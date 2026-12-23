//! The footer's conditional task, selection, and editable clipboard summary popovers.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gds::appearance::motion::{WORKSPACE_DURATION_MS, use_transition};
use gds::appearance::tokens::ICON_SIZE;
use gds::i18n;
use gds::ui::button::{ButtonSize, IconButtonProps};
use gds::ui::feedback::tooltip::{HintTooltipProps, wrap_tokens};
use gds::ui::{AnchoredPopoverProps, BadgeProps, IconName, IconProps, TagSize};
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, RwSignal, on_cleanup_local};
use zgui::task::spawn_local;
use zgui::view::{EventCx, Scoped, current_host, events, install_stylesheet};
use zgui::vocab::{Key, NamedKey, Role, SharedString};
use zgui::{include_css, view};
use zgui_ui::VirtualListProps;
use zgui_ui_primitives::{Align, Binding, Placement, Side};

pub(in crate::pages::workspace) use super::super::state::ui_flags::StatusKind as Kind;
use super::super::{
    projection::Geometry,
    state::{
        context::{Context, local_memo},
        menus::Surface,
        model::{Pane, Row},
    },
};
use crate::entities::file::{directory, ui::FileIcon};
use crate::shared::lib::clipboard::{Mode, Snapshot, UriSnapshot};

const CONTROL_SIZE: f32 = 24.0;
const TRIGGER_ICON_SIZE: f32 = 14.0;
const LABEL_MAX_WIDTH: f32 = 240.0;
const LABEL_MIN_WIDTH: f32 = 24.0;
const ESTIMATED_CHAR_WIDTH_PX: f32 = 7.2;
const LABEL_TRAILING_GAP: f32 = 8.0;
const POPOVER_ROW_HEIGHT: f32 = 32.0;
const POPOVER_MAX_LIST_HEIGHT: f32 = 312.0;
const ARTWORK_BADGE_RATIO: f32 = 0.55;

const STATUS_SHEET: &str = "gds-files-status";

const STATUS_CSS: &str = include_css!("status.css");

fn install_status_stylesheets() {
    gds::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        install_stylesheet(STATUS_SHEET, STATUS_CSS);
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(in crate::pages::workspace) struct Summary {
    pub icon: IconName,
    pub count: usize,
    pub label: String,
}

const fn should_collapse_status_badge(window_compact: bool, active_controls: usize) -> bool {
    window_compact || active_controls > 1
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TaskCancelState {
    NonCancellable,
    Cancellable,
    Cancelling,
}

enum Entry {
    Task {
        key: String,
        label: String,
        cancel_state: TaskCancelState,
    },
    Selection {
        tab: u64,
        row: Row,
    },
    Clipboard {
        expected: Arc<Snapshot>,
        path: PathBuf,
        icon: FileIcon,
    },
    ClipboardUri {
        expected: Arc<UriSnapshot>,
        uri: String,
        icon: FileIcon,
    },
}

fn uri_display_label(uri: &str) -> String {
    if let Ok(address) = gds::service::remote::Address::parse(uri) {
        let name = address.name();
        if !name.is_empty() {
            return name;
        }
        return address.to_string();
    }
    uri.rsplit('/')
        .find(|segment| !segment.is_empty())
        .unwrap_or(uri)
        .to_owned()
}

impl Entry {
    fn title(&self) -> String {
        match self {
            Self::Task { label, .. } => label.clone(),
            Self::Selection { row, .. } => match row {
                Row::File(entry) => entry.path.to_string_lossy().into_owned(),
                Row::Trash(entry) => entry.original_path.to_string_lossy().into_owned(),
                Row::Place(location) => location.display_address(),
                Row::Remote(entry) => entry.address.to_string(),
                Row::Archive(entry) => entry.address.display_address(),
                Row::Tag(tag) => tag.clone(),
                Row::Volume(volume) => volume.name.clone(),
            },
            Self::Clipboard { path, .. } => path.to_string_lossy().into_owned(),
            Self::ClipboardUri { uri, .. } => uri.clone(),
        }
    }
}

#[derive(Clone, Copy)]
struct ClipboardDetailState {
    icons: RwSignal<HashMap<PathBuf, ClipboardIcon>, LocalStorage>,
    removing: RwSignal<bool, LocalStorage>,
}

// Keep filesystem classification in the clipboard cache. Resolve directory artwork
// when rendering so a remapped folder updates without another filesystem probe.
#[derive(Clone, Copy)]
enum ClipboardIcon {
    Directory,
    DirectoryLink,
    Fixed(FileIcon),
}

impl ClipboardIcon {
    fn from_entry(entry: &directory::Entry) -> Self {
        if FileIcon::is_directory(entry) {
            if entry.kind == directory::EntryKind::SymbolicLink {
                Self::DirectoryLink
            } else {
                Self::Directory
            }
        } else {
            Self::Fixed(FileIcon::for_entry(entry))
        }
    }

    fn resolve(self, path: &Path) -> FileIcon {
        match self {
            Self::Directory => FileIcon::plain(FileIcon::directory_icon(path)),
            Self::DirectoryLink => FileIcon::badged(FileIcon::directory_icon(path), IconName::Link),
            Self::Fixed(icon) => icon,
        }
    }
}

pub(in crate::pages::workspace) struct StatusBar<'a>(pub &'a Context);

impl StatusBar<'_> {
    pub(in crate::pages::workspace) fn status_controls(&self) -> AnyView {
        let ctx = self.0.clone();
        AnyView::new(Scoped::new(move || {
            StatusBar(&ctx).status_controls_scoped()
        }))
    }

    fn status_controls_scoped(&self) -> AnyView {
        install_status_stylesheets();

        let is_files = local_memo({
            let ctx = self.0.clone();
            move || ctx.pane() == Pane::Files
        });

        let tasks_summary = local_memo({
            let ctx = self.0.clone();
            move || StatusBar(&ctx).status_summary(Kind::Tasks)
        });
        let selection_summary = local_memo({
            let ctx = self.0.clone();
            move || StatusBar(&ctx).status_summary(Kind::Selection)
        });
        let clipboard_summary = local_memo({
            let ctx = self.0.clone();
            move || StatusBar(&ctx).status_summary(Kind::Clipboard)
        });

        let active_count = Signal::derive_local(move || {
            usize::from(tasks_summary.get().count > 0)
                + usize::from(selection_summary.get().count > 0)
                + usize::from(clipboard_summary.get().count > 0)
        });
        let compact_badge = Signal::derive_local({
            let ctx = self.0.clone();
            move || {
                let geometry = Geometry(&ctx);
                let narrow = geometry.width_tier() != gds::ui::window::WidthTier::Wide
                    || geometry.narrow_collection()
                    || (geometry.height_tier() == gds::ui::window::HeightTier::Micro
                        && (ctx.inputs().footer_filter_open.get()
                            || ctx.inputs().recursive_search.get()
                            || !ctx.inputs().filter.get().is_empty()));
                should_collapse_status_badge(narrow, active_count.get())
            }
        });
        let controls_gap = Signal::derive_local({
            let ctx = self.0.clone();
            move || {
                if Geometry(&ctx).width_tier() != gds::ui::window::WidthTier::Wide {
                    0.0
                } else {
                    4.0
                }
            }
        });

        let clipboard_state = ClipboardDetailState {
            icons: RwSignal::new_local(HashMap::new()),
            removing: RwSignal::new_local(false),
        };
        self.observe_clipboard_icons(clipboard_state);

        let any_visible = Signal::derive_local({
            let ctx = self.0.clone();
            move || {
                is_files.get()
                    && (active_count.get() > 0
                        || matches!(ctx.services().menus.surface.get(), Surface::Status(_)))
            }
        });

        let render_ctx = self.0.clone();
        AnyView::new(view! {
            Show(when = move || any_visible.get()) {
                {{
                    let status = StatusBar(&render_ctx);
                    view! {
                        row(
                            class = "gds-files-status-controls",
                            style:gap = move || Some(format!("{:.1}px", controls_gap.get()))
                        ) {
                            {status.status_control(Kind::Tasks, tasks_summary, compact_badge, clipboard_state)}
                            {status.status_control(Kind::Selection, selection_summary, compact_badge, clipboard_state)}
                            {status.status_control(Kind::Clipboard, clipboard_summary, compact_badge, clipboard_state)}
                        }
                    }
                }}
            }
        })
    }

    fn observe_clipboard_icons(&self, state: ClipboardDetailState) {
        let ctx = self.0.clone();
        let icons_sig = state.icons;
        let catalog = directory::MimeCatalog::current();
        let revision = directory::MimeCatalog::revision();
        let seen_revision = std::cell::Cell::new(revision.get_untracked());
        let alive = Rc::new(std::cell::Cell::new(true));
        let alive_fx = Rc::clone(&alive);
        let fx = RenderEffect::new(move |_| {
            let current_revision = revision.get();
            if seen_revision.replace(current_revision) != current_revision {
                icons_sig.set(HashMap::new());
            }
            let snapshot = ctx.services().clipboard.snapshot();
            let Some(snapshot) = snapshot.filter(|snap| !snap.paths.is_empty()) else {
                if !icons_sig.with_untracked(HashMap::is_empty) {
                    icons_sig.set(HashMap::new());
                }
                return;
            };

            let mime = catalog.snapshot();
            let active_set: HashSet<&Path> = snapshot.paths.iter().map(PathBuf::as_path).collect();
            let mut local_hits: Vec<(PathBuf, ClipboardIcon)> = Vec::new();
            let mut to_probe: Vec<PathBuf> = Vec::new();

            icons_sig.with_untracked(|cached| {
                ctx.read_untracked(|ws| {
                    let tab_rows = &ws.tab().rows;
                    for path in &snapshot.paths {
                        if cached.contains_key(path.as_path()) {
                            continue;
                        }
                        if let Some(entry) = tab_rows.iter().find_map(|row| match row {
                            Row::File(item)
                                if item.path == *path && item.mime_generation.same(&mime) =>
                            {
                                Some(item)
                            }
                            _ => None,
                        }) {
                            local_hits.push((path.clone(), ClipboardIcon::from_entry(entry)));
                        } else {
                            to_probe.push(path.clone());
                        }
                    }
                });
            });

            let needs_prune = icons_sig
                .with_untracked(|cached| cached.keys().any(|p| !active_set.contains(p.as_path())));
            if needs_prune || !local_hits.is_empty() {
                icons_sig.update(|cached| {
                    cached.retain(|p, _| active_set.contains(p.as_path()));
                    for (path, icon) in local_hits {
                        cached.insert(path, icon);
                    }
                });
            }

            if to_probe.is_empty() {
                return;
            }
            let expected = Arc::clone(&snapshot);
            let alive_probe = Rc::clone(&alive_fx);
            ctx.blocking(
                "Inspect clipboard files",
                move || {
                    let probed = to_probe
                        .into_iter()
                        .map(|path| {
                            let icon = directory::Entry::inspect_in(&mime, &path).map_or_else(
                                |_| {
                                    ClipboardIcon::Fixed(FileIcon::plain(
                                        IconName::FileQuestionMark,
                                    ))
                                },
                                |entry| ClipboardIcon::from_entry(&entry),
                            );
                            (path, icon)
                        })
                        .collect::<Vec<_>>();
                    Ok((expected, probed))
                },
                move |ctx, result| {
                    if !alive_probe.get() {
                        return;
                    }
                    let Ok((expected, probed)) = result else {
                        return;
                    };
                    let still_matches =
                        ctx.services().clipboard.snapshot().is_some_and(|current| {
                            Arc::ptr_eq(&current, &expected) || current == expected
                        });
                    if still_matches
                        && revision.try_get_untracked() == Some(current_revision)
                        && !probed.is_empty()
                    {
                        let _ = icons_sig.try_update(|cached| {
                            for (path, icon) in probed {
                                cached.insert(path, icon);
                            }
                        });
                    }
                },
            );
        });
        on_cleanup_local(move || {
            alive.set(false);
            drop(fx);
        });
    }

    pub(in crate::pages::workspace) fn status_summary(&self, kind: Kind) -> Summary {
        if let Some(gds) = gds::app::Gds::try_current() {
            let _ = gds.i18n().language();
        }
        match kind {
            Kind::Tasks => {
                let tasks = self.0.background_task_list();
                let count = tasks.len();
                let label = match count {
                    0 => String::new(),
                    1 => tasks[0].display_label(),
                    _ => i18n::count("tasks-count", count),
                };
                Summary {
                    icon: IconName::ListTodo,
                    count,
                    label,
                }
            }
            Kind::Selection => self.0.read(|state| {
                let count = state.tab().navigation.view().selection.len();
                Summary {
                    icon: IconName::Check,
                    count,
                    label: if count == 0 {
                        String::new()
                    } else {
                        i18n::count("selection-count", count)
                    },
                }
            }),
            Kind::Clipboard => {
                if let Some(snapshot) = self
                    .0
                    .services()
                    .clipboard
                    .snapshot()
                    .filter(|snap| !snap.paths.is_empty())
                {
                    let count = snapshot.paths.len();
                    let icon = if snapshot.mode == Mode::Cut {
                        IconName::Scissors
                    } else {
                        IconName::Copy
                    };
                    let label = if let [path] = snapshot.paths.as_slice() {
                        path.file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy()
                            .into_owned()
                    } else {
                        i18n::count("item-count", count)
                    };
                    Summary { icon, count, label }
                } else if let Some(uri_snap) = self
                    .0
                    .services()
                    .clipboard
                    .uri_snapshot()
                    .filter(|snap| !snap.uris.is_empty())
                {
                    let count = uri_snap.uris.len();
                    let icon = if uri_snap.mode == Mode::Cut {
                        IconName::Scissors
                    } else {
                        IconName::Copy
                    };
                    let label = if let [uri] = uri_snap.uris.as_slice() {
                        uri_display_label(uri)
                    } else {
                        i18n::count("item-count", count)
                    };
                    Summary { icon, count, label }
                } else {
                    Summary {
                        icon: IconName::Copy,
                        count: 0,
                        label: String::new(),
                    }
                }
            }
        }
    }

    fn status_control(
        &self,
        kind: Kind,
        summary: Signal<Summary, LocalStorage>,
        compact_badge: Signal<bool, LocalStorage>,
        clipboard_state: ClipboardDetailState,
    ) -> AnyView {
        let open = Signal::derive_local({
            let ctx = self.0.clone();
            move || matches!(ctx.services().menus.surface.get(), Surface::Status(current) if current == kind)
        });
        let visible = Signal::derive_local(move || summary.get().count > 0 || open.get());

        let expanded_target =
            Signal::derive_local(move || if compact_badge.get() { 0.0 } else { 1.0 });
        let expanded = use_transition(expanded_target, WORKSPACE_DURATION_MS);

        let control_ctx = self.0.clone();
        AnyView::new(view! {
            Show(when = move || visible.get()) {
                {{
                    StatusBar(&control_ctx).status_control_mounted(
                        kind,
                        summary,
                        expanded,
                        open,
                        clipboard_state,
                    )
                }}
            }
        })
    }

    fn status_control_mounted(
        &self,
        kind: Kind,
        summary: Signal<Summary, LocalStorage>,
        expanded: Signal<f32, LocalStorage>,
        open: Signal<bool, LocalStorage>,
        clipboard_state: ClipboardDetailState,
    ) -> AnyView {
        let ctx = self.0.clone();
        AnyView::new(Scoped::new(move || {
            let anchor = NodeRef::new();
            let label_inner_ref = NodeRef::new();
            let label_size = label_inner_ref.observe_border_size();

            let toggle_ctx = ctx.clone();
            let close_ctx = ctx.clone();
            let details_ctx = ctx.clone();

            let open_binding = Binding::controlled(open, move |next: bool| {
                if !next {
                    close_ctx.services().menus.close();
                }
            });

            let title = Signal::derive_local(move || i18n::text(kind.title()));

            let show_badge = Signal::derive_local(move || {
                summary.get().count > 0 && expanded.get() < 1.0 - 1e-4
            });
            let show_label = Signal::derive_local(move || {
                !summary.get().label.is_empty() && expanded.get() > 1e-4
            });
            let badge_count = Signal::derive_local(move || summary.get().count);

            let toggle = Rc::new(move || {
                toggle_ctx.services().menus.surface.update(|surface| {
                    *surface = if matches!(surface, Surface::Status(current) if *current == kind) {
                        Surface::Closed
                    } else {
                        Surface::Status(kind)
                    };
                });
                if kind == Kind::Clipboard {
                    toggle_ctx.services().clipboard.refresh();
                }
            });
            let toggle_click = Rc::clone(&toggle);
            let toggle_key = toggle;

            let button = view! {
                HintTooltip(text = title) {
                    control(
                        node_ref = anchor,
                        class = "gds-files-status-button",
                        style:height = format!("{CONTROL_SIZE}px"),
                        tabindex = Focus::Sequential,
                        a11y:role = Role::Button,
                        a11y:label = move || SharedString::from(title.get()),
                        a11y:expanded = move || open.get(),
                        attr:data-open = move || open.get().then(|| "true".to_owned()),
                        on:click = move |ev: &mut EventCx<'_, events::Click>| {
                            ev.stop_propagation();
                            toggle_click();
                        },
                        on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                            if ev.modifiers.is_empty()
                                && (matches!(
                                    ev.key,
                                    Key::Named(NamedKey::Enter | NamedKey::Space)
                                ) || ev.key == Key::character(" "))
                            {
                                ev.prevent_default();
                                ev.stop_propagation();
                                toggle_key();
                            }
                        }
                    ) {
                        row(class = "gds-files-status-button-inner") {
                            box(class = "gds-files-status-icon-wrap") {
                                Icon(
                                    name = Signal::derive_local(move || summary.get().icon),
                                    size = TRIGGER_ICON_SIZE
                                ) {}
                                Show(when = move || show_badge.get()) {
                                    Badge(
                                        count = badge_count,
                                        size = TagSize::Xs,
                                        class = "gds-files-status-badge",
                                        style:opacity = move || {
                                            Some(format!("{:.3}", (1.0 - expanded.get()).clamp(0.0, 1.0)))
                                        }
                                    )
                                }
                            }
                            Show(when = move || show_label.get()) {
                                box(
                                    class = "gds-files-status-label-clip",
                                    style:opacity = move || {
                                        Some(format!("{:.3}", expanded.get().clamp(0.0, 1.0)))
                                    },
                                    style:margin-right = move || {
                                        Some(format!(
                                            "{:.2}px",
                                            LABEL_TRAILING_GAP * expanded.get().clamp(0.0, 1.0)
                                        ))
                                    },
                                    style:width = move || {
                                        let exp = expanded.get().clamp(0.0, 1.0);
                                        if exp >= 1.0 - 1e-4 {
                                            return None;
                                        }
                                        let scale = label_inner_ref.scale().max(1.0);
                                        let natural = label_size
                                            .get()
                                            .map(|sz| (sz.width.0 / scale).min(LABEL_MAX_WIDTH))
                                            .filter(|w| *w > 0.0)
                                            .unwrap_or_else(|| {
                                                let chars = summary.get().label.chars().count() as f32;
                                                (chars * ESTIMATED_CHAR_WIDTH_PX)
                                                    .clamp(LABEL_MIN_WIDTH, LABEL_MAX_WIDTH)
                                            });
                                        Some(format!("{:.2}px", natural * exp))
                                    }
                                ) {
                                    text(node_ref = label_inner_ref, class = "gds-files-status-label") {
                                        {move || summary.get().label}
                                    }
                                }
                            }
                        }
                    }
                }
            };

            view! {
                box(class = "gds-files-status-slot") {
                    {button}
                    AnchoredPopover(
                        anchor = anchor,
                        open = open_binding,
                        placement = Placement::new(Side::Top, Align::Start),
                        focus_trap = false,
                        label = title,
                        class = "gds-files-status-popover",
                    ) {
                        {{
                            let c = details_ctx.clone();
                            move || StatusBar(&c).status_details(kind, clipboard_state)
                        }}
                    }
                }
            }
        }))
    }

    fn status_details(&self, kind: Kind, clipboard_state: ClipboardDetailState) -> AnyView {
        let rows: Vec<Entry> = match kind {
            Kind::Tasks => self
                .0
                .background_task_list()
                .into_iter()
                .map(|task| {
                    let cancel_state = if !task.is_cancellable() {
                        TaskCancelState::NonCancellable
                    } else if task.is_cancelled() {
                        TaskCancelState::Cancelling
                    } else {
                        TaskCancelState::Cancellable
                    };
                    Entry::Task {
                        key: task.key.clone(),
                        label: task.display_label(),
                        cancel_state,
                    }
                })
                .collect(),
            Kind::Selection => {
                let (tab, rows) = self
                    .0
                    .read(|state| (state.tab().id, state.tab().selected()));
                rows.into_iter()
                    .map(|row| Entry::Selection { tab, row })
                    .collect()
            }
            Kind::Clipboard => {
                let icons = clipboard_state.icons.get();
                if let Some(snapshot) = self
                    .0
                    .services()
                    .clipboard
                    .snapshot()
                    .filter(|snap| !snap.paths.is_empty())
                {
                    snapshot
                        .paths
                        .iter()
                        .cloned()
                        .map(|path| {
                            let icon = icons
                                .get(&path)
                                .map(|icon| icon.resolve(&path))
                                .unwrap_or_else(|| FileIcon::plain(IconName::File));
                            Entry::Clipboard {
                                expected: Arc::clone(&snapshot),
                                path,
                                icon,
                            }
                        })
                        .collect()
                } else if let Some(uri_snap) = self
                    .0
                    .services()
                    .clipboard
                    .uri_snapshot()
                    .filter(|snap| !snap.uris.is_empty())
                {
                    let tab_remote_icons: HashMap<String, IconName> = self.0.read_untracked(|ws| {
                        ws.tab()
                            .rows
                            .iter()
                            .filter_map(|row| match row {
                                Row::Remote(entry) => Some((entry.address.to_string(), row.icon())),
                                _ => None,
                            })
                            .collect()
                    });
                    uri_snap
                        .uris
                        .iter()
                        .cloned()
                        .map(|uri| {
                            let icon = FileIcon::plain(
                                tab_remote_icons
                                    .get(&uri)
                                    .copied()
                                    .unwrap_or(IconName::Globe),
                            );
                            Entry::ClipboardUri {
                                expected: Arc::clone(&uri_snap),
                                uri,
                                icon,
                            }
                        })
                        .collect()
                } else {
                    Vec::new()
                }
            }
        };
        if rows.is_empty() {
            return AnyView::new(view! {
                text(class = "gds-files-status-empty") {{move || i18n::text(kind.empty())}}
            });
        }
        let rows = Rc::new(rows);
        let count = rows.len();
        let ctx = self.0.clone();
        let height = (count as f32 * POPOVER_ROW_HEIGHT).min(POPOVER_MAX_LIST_HEIGHT);
        AnyView::new(view! {
            box(
                class = "gds-files-status-list-wrap",
                style:height = format!("{height:.1}px")
            ) {
                VirtualList(
                    count = count,
                    row_size = POPOVER_ROW_HEIGHT,
                    label = i18n::text(kind.title()),
                    class = "gds-files-status-list",
                    row = move |index: usize| {
                        rows.get(index)
                            .map(|entry| StatusBar(&ctx).status_entry(entry, clipboard_state.removing))
                            .unwrap_or_else(|| AnyView::new(()))
                    }
                )
            }
        })
    }

    fn status_entry(
        &self,
        entry: &Entry,
        clipboard_removing: RwSignal<bool, LocalStorage>,
    ) -> AnyView {
        let title = entry.title();
        match entry {
            Entry::Task {
                key,
                label,
                cancel_state,
            } => {
                let ctx = self.0.clone();
                let task_key = key.clone();
                let display_label = match cancel_state {
                    TaskCancelState::Cancelling => {
                        format!("{label} — {}", i18n::text_untracked("tasks-cancelling"))
                    }
                    TaskCancelState::NonCancellable | TaskCancelState::Cancellable => label.clone(),
                };
                let action = match cancel_state {
                    TaskCancelState::NonCancellable => AnyView::new(()),
                    TaskCancelState::Cancellable | TaskCancelState::Cancelling => {
                        AnyView::new(view! {
                            IconButton(
                                icon = IconName::X,
                                label = Signal::derive_local(|| i18n::text("operation-cancel")),
                                size = ButtonSize::IconXs,
                                disabled = Signal::stored_local(*cancel_state == TaskCancelState::Cancelling),
                                on:click = move |_| {
                                    ctx.cancel_background_task(&task_key);
                                }
                            )
                        })
                    }
                };
                self.status_row(
                    FileIcon::plain(IconName::ListTodo),
                    display_label.clone(),
                    display_label,
                    action,
                )
            }
            Entry::Selection { tab, row } => {
                let tab = *tab;
                let ctx = self.0.clone();
                let key = row.key();
                let icon = match row {
                    Row::File(file_entry) => FileIcon::for_entry(file_entry),
                    _ => FileIcon::plain(row.icon()),
                };
                self.status_row(
                    icon,
                    row.label(),
                    title,
                    AnyView::new(view! {
                        IconButton(
                            icon = IconName::X,
                            label = Signal::derive_local(|| i18n::text("selection-remove-item")),
                            size = ButtonSize::IconXs,
                            on:click = move |_| {
                                ctx.update_selection(|state| {
                                    if state.tab().id != tab {
                                        return;
                                    }
                                    let visit = state.tab_mut().navigation.view_mut();
                                    visit.selection.remove(&key);
                                    if visit.anchor.as_ref() == Some(&key) {
                                        visit.anchor = None;
                                    }
                                    if visit.cursor.as_ref() == Some(&key) {
                                        visit.cursor = None;
                                    }
                                });
                            }
                        )
                    }),
                )
            }
            Entry::Clipboard {
                expected,
                path,
                icon,
            } => {
                let path = path.clone();
                let label = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned();
                let expected = Arc::clone(expected);
                let ctx = self.0.clone();
                self.status_row(
                    *icon,
                    label,
                    title,
                    AnyView::new(view! {
                        IconButton(
                            icon = IconName::X,
                            label = Signal::derive_local(|| i18n::text("clipboard-remove-item")),
                            size = ButtonSize::IconXs,
                            disabled = Signal::from(clipboard_removing.read_only()),
                            on:click = move |_| {
                                if clipboard_removing.get_untracked() {
                                    return;
                                }
                                clipboard_removing.set(true);
                                let notice = ctx.downgrade();
                                let expected = Arc::clone(&expected);
                                let path = path.clone();
                                let clipboard = ctx.services().clipboard.clone();
                                ctx.services().owner.with(|| {
                                    drop(spawn_local(async move {
                                        let outcome =
                                            clipboard.remove(expected, vec![path]).await;
                                        let _ = clipboard_removing.try_set(false);
                                        if let Err(error) = outcome
                                            && let Some(notice) = notice.upgrade()
                                        {
                                            notice.report_notice(error.to_string());
                                        }
                                    }));
                                });
                            }
                        )
                    }),
                )
            }
            Entry::ClipboardUri {
                expected,
                uri,
                icon,
            } => {
                let uri = uri.clone();
                let label = uri_display_label(&uri);
                let expected = Arc::clone(expected);
                let ctx = self.0.clone();
                self.status_row(
                    *icon,
                    label,
                    title,
                    AnyView::new(view! {
                        IconButton(
                            icon = IconName::X,
                            label = Signal::derive_local(|| i18n::text("clipboard-remove-item")),
                            size = ButtonSize::IconXs,
                            disabled = Signal::from(clipboard_removing.read_only()),
                            on:click = move |_| {
                                if clipboard_removing.get_untracked() {
                                    return;
                                }
                                clipboard_removing.set(true);
                                let notice = ctx.downgrade();
                                let expected = Arc::clone(&expected);
                                let uri = uri.clone();
                                let clipboard = ctx.services().clipboard.clone();
                                ctx.services().owner.with(|| {
                                    drop(spawn_local(async move {
                                        let outcome =
                                            clipboard.remove_uris(expected, vec![uri]).await;
                                        let _ = clipboard_removing.try_set(false);
                                        if let Err(error) = outcome
                                            && let Some(notice) = notice.upgrade()
                                        {
                                            notice.report_notice(error.to_string());
                                        }
                                    }));
                                });
                            }
                        )
                    }),
                )
            }
        }
    }

    fn status_row(&self, icon: FileIcon, label: String, title: String, action: AnyView) -> AnyView {
        let tooltip = wrap_tokens(&title);
        AnyView::new(view! {
            row(class = "gds-files-status-row") {
                {status_artwork(icon, ICON_SIZE)}
                box(class = "gds-files-status-row-body") {
                    HintTooltip(text = tooltip) {
                        text(class = "gds-files-status-row-label") {{label}}
                    }
                }
                box(class = "gds-files-status-row__action") {
                    {action}
                }
            }
        })
    }
}

fn status_artwork(icon: FileIcon, size: f32) -> AnyView {
    let badge = icon.badge().map(|badge_icon| {
        let badge_px = (size * ARTWORK_BADGE_RATIO).max(9.0);
        view! {
            box(class = "gds-files-status-row__artwork-badge") {
                Icon(name = badge_icon, size = badge_px)
            }
        }
        .into_view()
    });
    AnyView::new(view! {
        box(class = "gds-files-status-row__artwork") {
            Icon(name = icon.base(), size = size) {}
            {badge}
        }
    })
}

#[cfg(test)]
mod tests;
