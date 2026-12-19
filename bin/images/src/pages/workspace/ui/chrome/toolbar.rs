//! Command buttons, application menu, inline rename field, and workspace toolbar.

use gds::ui::{
    IconButtonProps,
    about::Application,
    button::ApplicationMenuButtonProps,
    field::InputFieldProps,
    menu::{AnchoredMenuProps, MenuModel, render_entries},
    settings::SubpageToolbarTitleProps,
};
use zgui::{component, reactive::UnsyncCallback, view, vocab::Role};
use zgui_ui_primitives::{Align, Binding, Placement, Side};

use super::super::{commands::Command, *};

fn action_label(p: Page, command: Command) -> String {
    if command == Command::Inspector {
        let shown = p.inspector_available() && p.window().prefs.state().with(|v| v.inspector_open);
        gds::i18n::text(if shown {
            "action-hide-inspector"
        } else {
            "action-show-inspector"
        })
    } else {
        command.label()
    }
}

pub(in crate::pages::workspace::ui) fn button(p: Page, c: Command) -> AnyView {
    let w = p.window();
    let vs = w.version;
    let cat = w.catalog_version;
    let busy = w.busy;
    let load_state = w.load_state;
    let subpage = w.subpage;
    let prefs = w.prefs.state();
    let disabled = Signal::derive_local(move || {
        vs.track();
        cat.track();
        busy.track();
        load_state.track();
        subpage.track();
        !p.enabled(c)
    });
    let toggled = match c {
        Command::Filmstrip => Some(Signal::derive_local(move || {
            let current = subpage.get();
            let shown = current.is_settings() || (!current.is_open() && p.filmstrip_available());
            shown && prefs.with(|s| s.filmstrip_open)
        })),
        Command::Inspector => Some(Signal::derive_local(move || {
            let shown = !subpage.get().is_open() && p.inspector_available();
            shown && prefs.with(|s| s.inspector_open)
        })),
        Command::Save => Some(Signal::derive_local(move || {
            vs.track();
            p.dirty()
        })),
        Command::Fit | Command::Actual | Command::Width | Command::Height => {
            Some(Signal::derive_local(move || {
                use crate::shared::geometry::FitMode;
                p.window().paint.track();
                p.read(|s| match c {
                    Command::Fit => s.transform.fit_mode == FitMode::FitToWindow,
                    Command::Actual => {
                        s.transform.fit_mode == FitMode::ActualPixels
                            || (s.transform.fit_mode == FitMode::Custom
                                && (s.transform.scale - 1.).abs() < 0.005)
                    }
                    Command::Width => s.transform.fit_mode == FitMode::FillWidth,
                    _ => s.transform.fit_mode == FitMode::FillHeight,
                })
            }))
        }
        _ => None,
    };
    AnyView::new(view! {
        IconButton(
            icon = c.icon(),
            label = Signal::derive_local(move || action_label(p, c)),
            disabled = disabled,
            toggled = toggled,
            shortcut = c.shortcut(),
            on:click = move |_| p.action(c),
        )
    })
}

#[component]
pub(super) fn AppMenu(page: Page) -> impl IntoView {
    use Command::*;
    let w = page.window();
    let open = page.popover_binding(ActivePopover::AppMenu);
    let active = Signal::derive_local(move || open.get().unwrap_or(false));
    let model = Signal::derive_local(move || {
        w.version.track();
        w.busy.track();
        w.load_state.track();
        let mut m = MenuModel::new();
        let push_item = |m: &mut MenuModel, cmd: Command| {
            m.item(
                cmd.label(),
                Some(cmd.icon()),
                cmd.shortcut(),
                !page.enabled(cmd),
                cmd == Trash,
                UnsyncCallback::new(move |()| {
                    open.write(false);
                    page.action(cmd);
                }),
            );
        };
        for group in [
            &[Open, OpenFolder, Paste][..],
            &[Save, SaveAs, Copy],
            &[EditMetadata, Rename, Reveal, OpenWith, Trash],
        ] {
            if !m.entries.is_empty() {
                m.separator();
            }
            for &cmd in group {
                push_item(&mut m, cmd);
            }
        }
        m.separator();
        push_item(&mut m, Fullscreen);
        push_item(&mut m, Settings);
        push_item(&mut m, Help);
        if gds::ui::logs::is_enabled() {
            push_item(&mut m, Logs);
        }
        push_item(&mut m, About);
        m
    });
    let anchor = NodeRef::new();
    view! {
        box {
            ApplicationMenuButton(
                node_ref = anchor,
                application = Application::try_cargo("gds-images"),
                label = Signal::derive_local(|| gds::i18n::text("action-app-menu")),
                active = active,
                on:click = move |_| open.write(!open.get_untracked().unwrap_or(false)),
            ) {}
            AnchoredMenu(
                anchor = anchor,
                open = open,
                placement = Placement::new(Side::Bottom, Align::Start),
            ) {
                {render_entries(model.get().entries)}
            }
        }
    }
}

#[component]
fn RenameInput(page: Page, value: RwSignal<String, LocalStorage>, node: NodeRef) -> impl IntoView {
    let fx = RenderEffect::new(move |prev: Option<bool>| {
        let mounted = node.get().is_some();
        if mounted && prev != Some(true) {
            node.focus();
            node.select_all();
        }
        mounted
    });
    on_cleanup_local(move || drop(fx));
    let binding = Binding::controlled(
        Signal::derive_local(move || value.get()),
        move |next: String| value.set(next),
    );
    view! {
        InputField(
            node_ref = node,
            value = binding,
            label = Signal::derive_local(|| gds::i18n::text("action-edit-location")),
            placeholder = Signal::derive_local(|| gds::i18n::text("path-placeholder")),
            on:pointer_down = |ev: &mut zgui::view::EventCx<'_, zgui::view::events::PointerDown>| {
                ev.stop_propagation();
            },
            on:focus_out = move |_| page.close_rename(),
        )
    }
}

#[component]
pub(super) fn WorkspaceToolbar(page: Page, micro: Signal<bool, LocalStorage>) -> impl IntoView {
    use Command::*;
    let w = page.window();
    let subpage = w.subpage;
    let inline_edit = w.inline_edit;
    let prefs = w.prefs.state();
    let version = w.version;
    let has_doc = Memo::new(move |_| {
        version.track();
        page.read(|s| s.doc.is_some())
    });
    let is_local = Memo::new(move |_| {
        version.track();
        page.path().is_some()
    });
    let is_renaming = Memo::new(move |_| matches!(inline_edit.get(), InlineEdit::Rename { .. }));
    move || {
        match subpage.get() {
            Subpage::Settings => {
                return zgui::view::Either::Left(AnyView::new(view! {
                    row(class = "images-toolbar") {
                        {move || (!micro.get()).then(|| {
                            view! {
                                IconButton(
                                    icon = Filmstrip.icon(),
                                    label = Signal::derive_local(move || Filmstrip.label()),
                                    shortcut = Filmstrip.shortcut(),
                                    toggled = Signal::derive_local(move || prefs.with(|s| s.filmstrip_open)),
                                    on:click = move |_| page.action(Filmstrip),
                                )
                            }
                            .into_view()
                        })}
                        SubpageToolbarTitle(label = Signal::derive_local(|| gds::i18n::text("settings-title")))
                    }
                }));
            }
            Subpage::Help => {
                return zgui::view::Either::Left(AnyView::new(view! {
                    row(class = "images-toolbar") {
                        SubpageToolbarTitle(label = Signal::derive_local(|| gds::i18n::text("help-title")))
                    }
                }));
            }
            Subpage::None => {}
        }
        let title = move || {
            if is_renaming.get()
                && let Some((value, node)) = page.rename_editor()
            {
                return AnyView::new(
                    view! { RenameInput(page = page, value = value, node = node) },
                );
            }
            if !has_doc.get() {
                return AnyView::new(());
            }
            let label = move || {
                page.window().version.track();
                page.read(|s| {
                    let Some(doc) = &s.doc else {
                        return String::new();
                    };
                    let name = doc.decoded.origin.display_name();
                    let dirty =
                        doc.is_dirty() || s.metadata.as_ref().is_some_and(MetadataState::is_dirty);
                    if dirty { format!("{name} *") } else { name }
                })
            };
            AnyView::new(view! {
                row(class = "images-location") {
                    control(
                        class = "images-filename",
                        a11y:role = Role::Label,
                        on:click = move |_| {
                            if page.enabled(Rename) {
                                page.action(Rename);
                            }
                        },
                    ) {{label}}
                    {move || is_local.get().then(|| (button(page, Reveal), button(page, Rename)))}
                }
            })
        };
        zgui::view::Either::Right(view! {
            row(class = "images-toolbar") {
                {button(page, Filmstrip)}
                {button(page, Save)}
                {button(page, Copy)}
                {button(page, Undo)}
                {button(page, Redo)}
                box(class = "images-title") {{title}}
                {button(page, Inspector)}
            }
        })
    }
}
