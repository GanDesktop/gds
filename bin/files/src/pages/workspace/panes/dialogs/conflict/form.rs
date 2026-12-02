//! Inline rename state, live collision validation, batch apply-to-all toggle, and footer buttons.

use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    rc::Rc,
};

use gds::ui::IconName;
use gds::ui::button::{ButtonProps, ButtonSize, ButtonVariant};
use gds::ui::feedback::dialog::{DialogDecision, handle_dialog_key_down};
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, RwSignal, Signal, UnsyncCallback, on_cleanup_local};
use zgui::view;
use zgui::vocab::{Key, NamedKey, Role};
use zgui_ui::{CheckboxProps, Checked, InputProps, LabelProps};
use zgui_ui_primitives::Binding;

use crate::{
    features::file_operations::{
        names,
        paste::{ConflictKind, EntryKind, PasteConflict},
    },
    pages::workspace::panes::ImeComposition,
    shared::i18n,
};

pub(super) struct ConflictActions {
    pub(super) confirm_rename: Rc<dyn Fn()>,
    pub(super) enter_or_auto_rename: Rc<dyn Fn()>,
    pub(super) exit_rename: Option<Rc<dyn Fn()>>,
    pub(super) skip: Rc<dyn Fn()>,
    pub(super) replace: Option<Rc<dyn Fn()>>,
    pub(super) merge: Option<Rc<dyn Fn()>>,
    pub(super) abort: Rc<dyn Fn()>,
}

pub(super) struct RenameFormState {
    pub(super) can_return_from_rename: bool,
    pub(super) initial_display: String,
    pub(super) selection_end: usize,
    pub(super) rename_mode: RwSignal<bool, LocalStorage>,
    pub(super) rename_value: RwSignal<String, LocalStorage>,
    pub(super) rename_validation: Signal<Result<OsString, String>, LocalStorage>,
    pub(super) rename_invalid: Signal<bool, LocalStorage>,
    pub(super) rename_error: Signal<Option<String>, LocalStorage>,
    pub(super) rename_modified: Signal<bool, LocalStorage>,
}

impl RenameFormState {
    pub(super) fn new(conflict: &PasteConflict) -> Self {
        let initial_suggestion = conflict.suggestion.clone();
        let non_utf8 = initial_suggestion.to_str().is_none();
        let initial_display = initial_suggestion.to_string_lossy().into_owned();
        let selection_end = initial_selection_end(&initial_display, conflict.source.kind);
        let occupied_names: Rc<HashSet<OsString>> = Rc::new(conflict.occupied_names.clone());
        let can_return_from_rename = matches!(
            conflict.kind,
            ConflictKind::FileIntoFile | ConflictKind::DirectoryIntoDirectory
        );

        let rename_mode = RwSignal::new_local(!can_return_from_rename);
        let rename_value = RwSignal::new_local(initial_display.clone());

        // Live validation checks both name syntax and whether the candidate already exists in this
        // destination folder, preventing dialog bounce-back.
        let val_initial = initial_suggestion;
        let val_initial_display = initial_display.clone();
        let val_occupied = occupied_names;
        let rename_validation: Signal<Result<OsString, String>, LocalStorage> =
            Signal::derive_local(move || {
                let current = rename_value.get();
                let candidate = if non_utf8 && current == val_initial_display {
                    val_initial.clone()
                } else {
                    OsString::from(current)
                };
                if let Err(error) = names::validate(OsStr::new(&candidate)) {
                    return Err(i18n::text_untracked(error.label_id()));
                }
                if val_occupied.contains(&candidate) {
                    let display = candidate.to_string_lossy().escape_debug().to_string();
                    return Err(gds::t_untracked!(
                        "transfer-conflict-rename-exists",
                        name = display
                    ));
                }
                Ok(candidate)
            });
        let rename_invalid = Signal::derive_local(move || rename_validation.with(Result::is_err));
        let rename_error = Signal::derive_local(move || rename_validation.get().err());
        let reset_reference = initial_display.clone();
        let rename_modified = Signal::derive_local(move || rename_value.get() != reset_reference);

        Self {
            can_return_from_rename,
            initial_display,
            selection_end,
            rename_mode,
            rename_value,
            rename_validation,
            rename_invalid,
            rename_error,
            rename_modified,
        }
    }

    pub(super) fn install_focus_effects(
        &self,
        body_node: NodeRef,
        input_node: NodeRef,
        apply_all: RwSignal<bool, LocalStorage>,
    ) {
        // Focus dialog body on initial mount when rename starts collapsed so Escape works immediately
        // without putting a distracting cursor in a hidden or secondary text field.
        let initial_body_focus = !self.can_return_from_rename;
        let body_focus_effect = RenderEffect::new(move |mounted_before: Option<bool>| {
            let mounted = body_node.get().is_some();
            if !initial_body_focus && mounted && mounted_before != Some(true) {
                body_node.focus();
            }
            mounted
        });
        on_cleanup_local(move || drop(body_focus_effect));

        // Whenever the inline rename input mounts (either on TypeMismatch open or after clicking
        // "Rename…"), focus it and select the suggested filename stem.
        let focus_text = self.initial_display.clone();
        let selection_end = self.selection_end;
        let rename_mode = self.rename_mode;
        let rename_value = self.rename_value;
        let input_focus_effect = RenderEffect::new(move |mounted_before: Option<bool>| {
            let mounted = rename_mode.get() && !apply_all.get() && input_node.get().is_some();
            if mounted && mounted_before != Some(true) {
                input_node.focus();
                let current = rename_value.get_untracked();
                let text_to_select = if current == focus_text {
                    &focus_text
                } else {
                    &current
                };
                input_node.set_value(text_to_select);
                let end = if current == focus_text {
                    selection_end
                } else {
                    text_to_select.len()
                };
                input_node.set_selection(0..end);
            }
            mounted
        });
        on_cleanup_local(move || drop(input_focus_effect));
    }
}

pub(super) fn render_rename_panel(
    form: &RenameFormState,
    apply_all: RwSignal<bool, LocalStorage>,
    input_node: NodeRef,
    ime: ImeComposition,
    on_confirm: Rc<dyn Fn()>,
    on_escape: Rc<dyn Fn()>,
    decision_cb: UnsyncCallback<DialogDecision>,
) -> impl Fn() -> Option<AnyView> + 'static {
    let rename_mode = form.rename_mode;
    let rename_value = form.rename_value;
    let rename_invalid = form.rename_invalid;
    let rename_error = form.rename_error;
    let rename_modified = form.rename_modified;
    let reset_display_value = form.initial_display.clone();
    let selection_end = form.selection_end;

    move || {
        ime.reset();
        let in_manual_rename = rename_mode.get() && !apply_all.get();
        if !in_manual_rename {
            return None;
        }
        let reset_val = reset_display_value.clone();
        let key_confirm = Rc::clone(&on_confirm);
        let key_esc = Rc::clone(&on_escape);
        let ime_attrs = ime.attrs();
        let ime_key = ime.clone();
        Some(AnyView::new(view! {
            column(class = "gds-files-conflict__rename") {
                row(class = "gds-files-conflict__rename-head") {
                    text(class = "gds-files-conflict__rename-label") {
                        {i18n::text("transfer-conflict-rename-label")}
                    }
                    {{
                        let reset_val = reset_val.clone();
                        move || {
                            rename_modified.get().then(|| {
                                let reset_val = reset_val.clone();
                                AnyView::new(view! {
                                    Button(
                                        variant = ButtonVariant::Ghost,
                                        size = ButtonSize::Xs,
                                        on:click = move |_| {
                                            rename_value.set(reset_val.clone());
                                            input_node.set_value(&reset_val);
                                            input_node.focus();
                                            input_node.set_selection(0..selection_end);
                                        },
                                    ) {
                                        {i18n::text("transfer-conflict-rename-reset")}
                                    }
                                })
                            })
                        }
                    }}
                }
                Input(
                    value = rename_value,
                    placeholder = i18n::text("transfer-conflict-placeholder"),
                    invalid = rename_invalid,
                    node_ref = input_node,
                    {..ime_attrs},
                    on:key_down = move |event| {
                        if ime_key.is_active() {
                            return;
                        }
                        if event.key == Key::Named(NamedKey::Enter)
                            && !event.modifiers.control()
                            && !event.modifiers.alt()
                            && !event.modifiers.meta()
                        {
                            event.prevent_default();
                            event.stop_propagation();
                            key_confirm();
                        } else if event.key == Key::Named(NamedKey::Escape) {
                            event.prevent_default();
                            event.stop_propagation();
                            key_esc();
                        } else {
                            handle_dialog_key_down(false, decision_cb, event);
                        }
                    },
                ) {}
                {move || rename_error.get().map(|text| view! {
                    text(
                        class = "gds-files-conflict__error",
                        a11y:role = Role::Alert,
                    ) {
                        {text}
                    }
                })}
            }
        }))
    }
}

pub(super) fn render_apply_all_section(
    kind: ConflictKind,
    has_more_conflicts_possible: bool,
    can_return_from_rename: bool,
    rename_mode: RwSignal<bool, LocalStorage>,
    apply_all: RwSignal<bool, LocalStorage>,
    batch_node: NodeRef,
) -> impl Fn() -> Option<AnyView> + 'static {
    let apply_all_label_key = match kind {
        ConflictKind::FileIntoFile => "transfer-conflict-apply-all-files",
        ConflictKind::DirectoryIntoDirectory => "transfer-conflict-apply-all-folders",
        ConflictKind::TypeMismatch | ConflictKind::SameEntry => "transfer-conflict-apply-all-other",
    };

    move || {
        if !has_more_conflicts_possible || (can_return_from_rename && rename_mode.get()) {
            return None;
        }
        let box_ref = NodeRef::new();
        let lbl_ref = NodeRef::new();
        let checked = Binding::controlled(
            Signal::derive_local(move || {
                if apply_all.get() {
                    Checked::Yes
                } else {
                    Checked::No
                }
            }),
            move |next: Checked| {
                let is_checked = matches!(next, Checked::Yes);
                apply_all.set(is_checked);
                if is_checked && can_return_from_rename {
                    rename_mode.set(false);
                }
            },
        );
        Some(AnyView::new(view! {
            column(node_ref = batch_node, class = "gds-files-conflict__batch") {
                row(class = "gds-files-conflict__apply-all") {
                    Checkbox(
                        node_ref = box_ref,
                        checked = checked,
                        labelled_by = lbl_ref,
                    )
                    Label(node_ref = lbl_ref, control = box_ref) {
                        {i18n::text(apply_all_label_key)}
                    }
                }
            }
        }))
    }
}

pub(super) fn render_footer_actions(
    form: &RenameFormState,
    apply_all: RwSignal<bool, LocalStorage>,
    actions: ConflictActions,
) -> impl Fn() -> AnyView + 'static {
    let can_return_from_rename = form.can_return_from_rename;
    let rename_mode = form.rename_mode;
    let rename_invalid = form.rename_invalid;
    let footer_abort = actions.abort;
    let footer_skip = actions.skip;
    let footer_enter_rename = actions.enter_or_auto_rename;
    let footer_confirm_rename = actions.confirm_rename;
    let footer_exit_rename = actions.exit_rename;
    let footer_merge = actions.merge;
    let footer_replace = actions.replace;

    move || {
        let is_all = apply_all.get();
        let in_manual_rename = rename_mode.get() && !is_all;

        if in_manual_rename {
            let back_btn = footer_exit_rename.clone().map(|exit| {
                AnyView::new(view! {
                    Button(
                        variant = ButtonVariant::Outline,
                        icon = IconName::ArrowLeft,
                        on:click = move |_| exit(),
                    ) {
                        {i18n::text("transfer-conflict-back")}
                    }
                })
            });
            let skip_btn = (!can_return_from_rename).then(|| {
                let skip = Rc::clone(&footer_skip);
                AnyView::new(view! {
                    Button(
                        variant = ButtonVariant::Outline,
                        on:click = move |_| skip(),
                    ) {
                        {i18n::text("transfer-conflict-skip")}
                    }
                })
            });
            let abort = Rc::clone(&footer_abort);
            let confirm = Rc::clone(&footer_confirm_rename);
            AnyView::new(view! {
                row(class = "gds-files-conflict__actions") {
                    {back_btn}
                    Button(
                        variant = ButtonVariant::Outline,
                        icon = IconName::X,
                        on:click = move |_| abort(),
                    ) {
                        {i18n::text("transfer-conflict-abort")}
                    }
                    box(class = "gds-files-conflict__spacer") {}
                    {skip_btn}
                    Button(
                        variant = ButtonVariant::Default,
                        icon = IconName::Check,
                        disabled = rename_invalid,
                        on:click = move |_| confirm(),
                    ) {
                        {i18n::text("transfer-conflict-rename-confirm")}
                    }
                }
            })
        } else {
            let abort = Rc::clone(&footer_abort);
            let skip = Rc::clone(&footer_skip);
            let rename_or_auto = Rc::clone(&footer_enter_rename);
            let skip_key = if is_all {
                "transfer-conflict-skip-all"
            } else {
                "transfer-conflict-skip"
            };
            let rename_key = if is_all {
                "transfer-conflict-keep-both"
            } else {
                "transfer-conflict-rename"
            };
            let rename_icon = if is_all {
                IconName::CopyPlus
            } else {
                IconName::Pencil
            };
            let rename_variant = if footer_merge.is_none() && footer_replace.is_none() {
                ButtonVariant::Default
            } else {
                ButtonVariant::Outline
            };
            let merge_btn = footer_merge.clone().map(|merge| {
                let key = if is_all {
                    "transfer-conflict-merge-all"
                } else {
                    "transfer-conflict-merge"
                };
                AnyView::new(view! {
                    Button(
                        variant = ButtonVariant::Default,
                        icon = IconName::FolderInput,
                        on:click = move |_| merge(),
                    ) {
                        {i18n::text(key)}
                    }
                })
            });
            let replace_btn = footer_replace.clone().map(|replace| {
                let key = if is_all {
                    "transfer-conflict-replace-all"
                } else {
                    "transfer-conflict-replace"
                };
                AnyView::new(view! {
                    Button(
                        variant = ButtonVariant::Destructive,
                        icon = IconName::RefreshCw,
                        on:click = move |_| replace(),
                    ) {
                        {i18n::text(key)}
                    }
                })
            });
            AnyView::new(view! {
                row(class = "gds-files-conflict__actions") {
                    Button(
                        variant = ButtonVariant::Outline,
                        icon = IconName::X,
                        on:click = move |_| abort(),
                    ) {
                        {i18n::text("transfer-conflict-abort")}
                    }
                    box(class = "gds-files-conflict__spacer") {}
                    Button(
                        variant = ButtonVariant::Outline,
                        on:click = move |_| skip(),
                    ) {
                        {i18n::text(skip_key)}
                    }
                    Button(
                        variant = rename_variant,
                        icon = rename_icon,
                        on:click = move |_| rename_or_auto(),
                    ) {
                        {i18n::text(rename_key)}
                    }
                    {merge_btn}
                    {replace_btn}
                }
            })
        }
    }
}

pub(super) fn initial_selection_end(display: &str, kind: EntryKind) -> usize {
    if kind != EntryKind::Directory
        && let Some(parts) = names::split_name(OsStr::new(display))
        && let Some(stem) = parts.stem.to_str()
        && display.starts_with(stem)
        && display.as_bytes().get(stem.len()) == Some(&b'.')
    {
        return stem.len();
    }
    display.len()
}
