//! Modal dialog for creating a new archive (format, level, optional encryption).

use std::{cell::Cell, path::PathBuf, rc::Rc};

use gds::service::archive::{CompressionLevel, CreateOptions, WriteFormat};
use gds::t;
use gds::ui::feedback::dialog::{
    DialogActionsProps, DialogDecision, DialogFooterProps, DialogHeaderProps, DialogTitleProps,
    handle_dialog_key_down,
};
use gds::ui::field::{InputFieldProps, PasswordFieldProps};
use gds::ui::forms::checkbox::bool_binding;
use gds::ui::segmented::{SegmentedControlProps, SegmentedOption, SegmentedSize};
use gds::ui::{CheckboxProps, FormFieldProps, IconName, IconProps, SelectFieldProps, SelectOption};
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, RwSignal, Signal, UnsyncCallback, on_cleanup_local};
use zgui::view::{EventCx, ListenerOptions, ShowProps, events, install_stylesheet};
use zgui::vocab::{Key, NamedKey};
use zgui::{include_css, view};
use zgui_ui_primitives::Binding;

use crate::pages::workspace::{
    panes::ImeComposition,
    state::{
        context::Context,
        model::{CompressRequest, CompressSubmission, Prompt},
        name_form::PromptDecisionSlot,
    },
};
use crate::shared::i18n;

const COMPRESS_SHEET: &str = "gds-files-compress";
const COMPRESS_CSS: &str = include_css!("compress.css");
const FALLBACK_STEM: &str = "archive";

/// Supported output formats in preferred display order.
pub(in crate::pages::workspace) const SUPPORTED_FORMATS: [WriteFormat; 7] = [
    WriteFormat::Zip,
    WriteFormat::TarZst,
    WriteFormat::TarGz,
    WriteFormat::TarXz,
    WriteFormat::TarBz2,
    WriteFormat::Tar,
    WriteFormat::SevenZ,
];

/// Validation failures returned by [`validate_compress_form`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) enum CompressValidationError {
    EmptyName,
    InvalidName,
    PasswordMismatch,
}

impl CompressValidationError {
    pub(in crate::pages::workspace) const fn label_id(self) -> &'static str {
        match self {
            Self::EmptyName => "archive-compress-error-empty-name",
            Self::InvalidName => "archive-compress-error-invalid-name",
            Self::PasswordMismatch => "archive-compress-error-password-mismatch",
        }
    }
}

/// Pure retained view-model snapshot kept during dialog close animations.
#[derive(Clone)]
pub(in crate::pages::workspace) struct CompressSnapshot {
    pub sources: Vec<PathBuf>,
    pub initial_name: String,
    pub initial_format: WriteFormat,
}

impl CompressSnapshot {
    pub(in crate::pages::workspace) fn from_request(req: &CompressRequest) -> Self {
        Self {
            sources: req.sources.clone(),
            initial_name: req.initial_name.clone(),
            initial_format: req.initial_format,
        }
    }
}

pub(in crate::pages::workspace) const fn format_id(format: WriteFormat) -> &'static str {
    match format {
        WriteFormat::Zip => "zip",
        WriteFormat::TarZst => "tar.zst",
        WriteFormat::TarGz => "tar.gz",
        WriteFormat::TarXz => "tar.xz",
        WriteFormat::TarBz2 => "tar.bz2",
        WriteFormat::Tar => "tar",
        WriteFormat::SevenZ => "7z",
    }
}

pub(in crate::pages::workspace) fn format_from_id(id: &str) -> Option<WriteFormat> {
    match id {
        "zip" => Some(WriteFormat::Zip),
        "tar.zst" => Some(WriteFormat::TarZst),
        "tar.gz" => Some(WriteFormat::TarGz),
        "tar.xz" => Some(WriteFormat::TarXz),
        "tar.bz2" => Some(WriteFormat::TarBz2),
        "tar" => Some(WriteFormat::Tar),
        "7z" => Some(WriteFormat::SevenZ),
        _ => None,
    }
}

pub(in crate::pages::workspace) const fn level_id(level: CompressionLevel) -> &'static str {
    match level {
        CompressionLevel::Fast => "fast",
        CompressionLevel::Normal => "normal",
        CompressionLevel::Maximum => "maximum",
    }
}

pub(in crate::pages::workspace) fn level_from_id(id: &str) -> Option<CompressionLevel> {
    match id {
        "fast" => Some(CompressionLevel::Fast),
        "normal" => Some(CompressionLevel::Normal),
        "maximum" => Some(CompressionLevel::Maximum),
        _ => None,
    }
}

/// Replaces `old_format`'s extension (or any known write extension) on `current_name` with
/// `new_format.extension()`, falling back to `"archive"` if the stem would be empty.
pub(in crate::pages::workspace) fn replace_format_extension(
    current_name: &str,
    old_format: WriteFormat,
    new_format: WriteFormat,
) -> String {
    let lower = current_name.to_ascii_lowercase();
    let old_ext = old_format.extension();
    let stem = if let Some(stripped) = strip_suffix_ci(current_name, &lower, old_ext) {
        stripped
    } else {
        SUPPORTED_FORMATS
            .iter()
            .find_map(|fmt| strip_suffix_ci(current_name, &lower, fmt.extension()))
            .unwrap_or(current_name)
    };
    let stem = if stem.is_empty() { FALLBACK_STEM } else { stem };
    format!("{stem}{}", new_format.extension())
}

fn strip_suffix_ci<'a>(raw: &'a str, lower: &str, ext: &str) -> Option<&'a str> {
    lower
        .ends_with(ext)
        .then(|| raw.get(..raw.len().saturating_sub(ext.len())))
        .flatten()
}

/// Validates archive name and password confirmation, ensuring the returned filename ends with
/// `format.extension()`.
pub(in crate::pages::workspace) fn validate_compress_form(
    name: &str,
    format: WriteFormat,
    password: &str,
    confirm_password: &str,
) -> Result<String, CompressValidationError> {
    if name.trim().is_empty() {
        return Err(CompressValidationError::EmptyName);
    }
    if name == "." || name == ".." || name.contains(['/', '\0']) {
        return Err(CompressValidationError::InvalidName);
    }
    if format.supports_encryption() && !password.is_empty() && password != confirm_password {
        return Err(CompressValidationError::PasswordMismatch);
    }
    let ext = format.extension();
    let final_name = if name.to_ascii_lowercase().ends_with(ext) {
        name.to_owned()
    } else {
        format!("{name}{ext}")
    };
    Ok(final_name)
}

fn stem_selection_end(name: &str, format: WriteFormat) -> usize {
    let lower = name.to_ascii_lowercase();
    strip_suffix_ci(name, &lower, format.extension()).map_or(name.len(), str::len)
}

fn source_summary(sources: &[PathBuf]) -> String {
    if let [only] = sources {
        let name = only
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| only.display().to_string());
        t!("archive-compress-single-summary", name = name)
    } else {
        gds::i18n::count("archive-compress-sources-count", sources.len())
    }
}

fn format_options() -> Vec<SelectOption> {
    SUPPORTED_FORMATS
        .into_iter()
        .map(|fmt| SelectOption::new(format_id(fmt), fmt.extension()))
        .collect()
}

fn level_options() -> Vec<SegmentedOption> {
    vec![
        SegmentedOption::new(
            level_id(CompressionLevel::Fast),
            i18n::text("archive-compress-level-fast"),
        ),
        SegmentedOption::new(
            level_id(CompressionLevel::Normal),
            i18n::text("archive-compress-level-normal"),
        ),
        SegmentedOption::new(
            level_id(CompressionLevel::Maximum),
            i18n::text("archive-compress-level-maximum"),
        ),
    ]
}

fn make_input_key_attrs(
    ime: &ImeComposition,
    submit: Rc<dyn Fn()>,
    cancel: Rc<dyn Fn()>,
    decision_cb: UnsyncCallback<DialogDecision>,
) -> Attrs {
    let key_ime = ime.clone();
    ime.attrs().listener(
        events::KEY_DOWN,
        ListenerOptions::DEFAULT,
        move |event: &mut EventCx<'_, events::KeyDown>| {
            if key_ime.is_active() {
                return;
            }
            if event.key == Key::Named(NamedKey::Enter)
                && !event.modifiers.control()
                && !event.modifiers.alt()
                && !event.modifiers.meta()
            {
                event.prevent_default();
                event.stop_propagation();
                submit();
            } else if event.key == Key::Named(NamedKey::Escape) {
                event.prevent_default();
                event.stop_propagation();
                cancel();
            } else {
                handle_dialog_key_down(false, decision_cb, event);
            }
        },
    )
}

pub(in crate::pages::workspace) fn render_compress_dialog(
    snapshot: CompressSnapshot,
    ctx: &Context,
    generation: u64,
    submit: Rc<dyn Fn(CompressSubmission)>,
    decision_slot: Option<&PromptDecisionSlot>,
) -> AnyView {
    if zgui::view::current_host().is_some() {
        install_stylesheet(COMPRESS_SHEET, COMPRESS_CSS);
    }

    let name = RwSignal::new_local(snapshot.initial_name.clone());
    let format = RwSignal::new_local(snapshot.initial_format);
    let level = RwSignal::new_local(CompressionLevel::Normal);
    let password = RwSignal::new_local(String::new());
    let confirm_password = RwSignal::new_local(String::new());
    let encrypt_filenames = RwSignal::new_local(false);
    let name_error = RwSignal::new_local(Option::<String>::None);
    let password_error = RwSignal::new_local(Option::<String>::None);

    let ime = ImeComposition::new();
    let settled = Rc::new(Cell::new(false));
    let name_node = NodeRef::new();

    if decision_slot.is_some() {
        let initial_name = snapshot.initial_name.clone();
        let initial_format = snapshot.initial_format;
        let focus_effect = RenderEffect::new(move |mounted_before: Option<bool>| {
            let mounted = name_node.get().is_some();
            if mounted && mounted_before != Some(true) {
                let end = stem_selection_end(&initial_name, initial_format);
                name_node.focus();
                name_node.set_value(&initial_name);
                name_node.set_selection(0..end);
            }
            mounted
        });
        on_cleanup_local(move || drop(focus_effect));
    }

    let clear_name_fx = RenderEffect::new(move |prev: Option<String>| {
        let current = name.get();
        if prev.as_deref() != Some(current.as_str()) && prev.is_some() {
            name_error.set(None);
        }
        current
    });
    on_cleanup_local(move || drop(clear_name_fx));

    let clear_pw_fx = RenderEffect::new(move |prev: Option<(String, String)>| {
        let current = (password.get(), confirm_password.get());
        if prev.as_ref() != Some(&current) && prev.is_some() {
            password_error.set(None);
        }
        current
    });
    on_cleanup_local(move || drop(clear_pw_fx));

    let title = Signal::derive_local(|| i18n::text("archive-compress-title"));
    let sources_for_summary = snapshot.sources.clone();
    let summary = Signal::derive_local(move || source_summary(&sources_for_summary));
    let name_label = Signal::derive_local(|| i18n::text("archive-compress-name-label"));
    let name_placeholder = Signal::derive_local(|| i18n::text("archive-compress-name-placeholder"));
    let format_label = Signal::derive_local(|| i18n::text("archive-compress-format-label"));
    let level_label = Signal::derive_local(|| i18n::text("archive-compress-level-label"));
    let pw_label = Signal::derive_local(|| i18n::text("archive-compress-password-label"));
    let pw_placeholder =
        Signal::derive_local(|| i18n::text("archive-compress-password-placeholder"));
    let pw_hint = Signal::derive_local(|| i18n::text("archive-compress-password-hint"));
    let confirm_pw_label =
        Signal::derive_local(|| i18n::text("archive-compress-confirm-password-label"));
    let confirm_pw_placeholder =
        Signal::derive_local(|| i18n::text("archive-compress-confirm-password-placeholder"));
    let confirm_label = Signal::derive_local(|| i18n::text("archive-compress-submit"));
    let cancel_label = Signal::derive_local(|| i18n::text("operation-cancel"));
    let name_invalid = Signal::derive_local(move || name_error.with(Option::is_some));
    let pw_invalid = Signal::derive_local(move || password_error.with(Option::is_some));

    let format_value = Binding::controlled(
        Signal::derive_local(move || format_id(format.get()).to_owned()),
        move |next_id: String| {
            let Some(next_fmt) = format_from_id(&next_id) else {
                return;
            };
            let prev_fmt = format.get_untracked();
            if prev_fmt == next_fmt {
                return;
            }
            let updated_name = replace_format_extension(&name.get_untracked(), prev_fmt, next_fmt);
            format.set(next_fmt);
            name.set(updated_name.clone());
            name_node.set_value(&updated_name);
            name_error.set(None);
            password_error.set(None);
            if !next_fmt.supports_filename_encryption() {
                encrypt_filenames.set(false);
            }
        },
    );
    let format_opts = Signal::derive_local(format_options);
    let level_opts = Signal::derive_local(level_options);
    let level_value = Signal::derive_local(move || level_id(level.get()).to_owned());
    let on_level_change = UnsyncCallback::new(move |next_id: String| {
        if let Some(next_level) = level_from_id(&next_id) {
            level.set(next_level);
        }
    });
    let encrypt_names_disabled = Signal::derive_local(move || password.with(String::is_empty));
    let encrypt_names_checked = bool_binding(
        Signal::derive_local(move || !password.with(String::is_empty) && encrypt_filenames.get()),
        move |next: bool| encrypt_filenames.set(next),
    );

    let ctx_submit = ctx.clone();
    let submit_settled = Rc::clone(&settled);
    let submit_action: Rc<dyn Fn()> = Rc::new(move || {
        if submit_settled.get()
            || !ctx_submit
                .prompts()
                .is_current(generation, |p| matches!(p, Prompt::Compress(_)))
        {
            return;
        }
        let current_name = name.get_untracked();
        let current_format = format.get_untracked();
        let secret = password.get_untracked();
        let confirm = confirm_password.get_untracked();
        match validate_compress_form(&current_name, current_format, &secret, &confirm) {
            Ok(file_name) => {
                let chosen_pw =
                    (current_format.supports_encryption() && !secret.is_empty()).then_some(secret);
                let encrypt_headers = current_format.supports_filename_encryption()
                    && chosen_pw.is_some()
                    && encrypt_filenames.get_untracked();
                let options = CreateOptions {
                    format: current_format,
                    level: level.get_untracked(),
                    password: chosen_pw,
                    encrypt_filenames: encrypt_headers,
                };
                submit_settled.set(true);
                name_error.set(None);
                password_error.set(None);
                password.set(String::new());
                confirm_password.set(String::new());
                if ctx_submit
                    .prompts()
                    .close_if_current(generation, |p| matches!(p, Prompt::Compress(_)))
                {
                    submit(CompressSubmission { file_name, options });
                }
            }
            Err(
                err @ (CompressValidationError::EmptyName | CompressValidationError::InvalidName),
            ) => {
                name_error.set(Some(i18n::text_untracked(err.label_id())));
                name_node.focus();
            }
            Err(err @ CompressValidationError::PasswordMismatch) => {
                password_error.set(Some(i18n::text_untracked(err.label_id())));
            }
        }
    });

    let ctx_cancel = ctx.clone();
    let cancel_settled = settled;
    let cancel_action: Rc<dyn Fn()> = Rc::new(move || {
        if cancel_settled.get()
            || !ctx_cancel
                .prompts()
                .is_current(generation, |p| matches!(p, Prompt::Compress(_)))
        {
            return;
        }
        cancel_settled.set(true);
        password.set(String::new());
        confirm_password.set(String::new());
        ctx_cancel.cancel_prompt();
    });

    let decision_submit = Rc::clone(&submit_action);
    let decision_cancel = Rc::clone(&cancel_action);
    let decision_ime = ime.clone();
    let decision_cb = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision_ime.is_active() {
            return;
        }
        match decision {
            DialogDecision::Confirm => decision_submit(),
            DialogDecision::Cancel | DialogDecision::Dismiss => decision_cancel(),
        }
    });

    if let Some(slot) = decision_slot {
        slot.register(false, Some(ime.flag()), decision_cb);
    }

    let name_attrs = make_input_key_attrs(
        &ime,
        Rc::clone(&submit_action),
        Rc::clone(&cancel_action),
        decision_cb,
    );
    let enc_key_factory = zgui::reactive::StoredValue::new_local((
        ime.clone(),
        Rc::clone(&submit_action),
        Rc::clone(&cancel_action),
        decision_cb,
    ));
    let make_enc_attrs = move || {
        enc_key_factory.with_value(|(ime, submit, cancel, decision_cb)| {
            make_input_key_attrs(ime, Rc::clone(submit), Rc::clone(cancel), *decision_cb)
        })
    };

    let dialog_cancel = cancel_action;
    let dialog_ime = ime;

    AnyView::new(view! {
        column(
            class = "gds-files-compress",
            on:key_down = move |event| {
                if dialog_ime.is_active() {
                    return;
                }
                if event.key == Key::Named(NamedKey::Escape) {
                    event.prevent_default();
                    event.stop_propagation();
                    dialog_cancel();
                    return;
                }
                handle_dialog_key_down(false, decision_cb, event);
            },
        ) {
            DialogHeader {
                row(class = "gds-files-compress__title-row") {
                    Icon(
                        name = IconName::FileArchive,
                        size = 18.0,
                        class = "gds-files-compress__title-icon",
                    )
                    DialogTitle { {move || title.get()} }
                }
            }
            text(class = "gds-files-compress__summary") { {move || summary.get()} }
            FormField(
                label = name_label,
                error = name_error.read_only(),
                for_control = name_node,
            ) {
                InputField(
                    value = name,
                    placeholder = name_placeholder,
                    invalid = name_invalid,
                    node_ref = name_node,
                    input_attrs = name_attrs,
                ) {}
            }
            FormField(label = format_label) {
                SelectField(
                    value = format_value,
                    options = format_opts,
                    label = i18n::text_untracked("archive-compress-format-label"),
                ) {}
            }
            Show(when = move || format.get() != WriteFormat::Tar) {
                FormField(label = level_label) {
                    SegmentedControl(
                        options = level_opts,
                        value = level_value,
                        on_change = on_level_change,
                        size = SegmentedSize::Md,
                        label = level_label,
                        class = "gds-files-compress__level",
                    ) {}
                }
            }
            Show(when = move || format.get().supports_encryption()) {
                column(class = "gds-files-compress__encryption") {
                    FormField(label = pw_label, description = pw_hint) {
                        PasswordField(
                            value = password,
                            placeholder = pw_placeholder,
                            leading_icon = None,
                            input_attrs = make_enc_attrs(),
                        ) {}
                    }
                    FormField(label = confirm_pw_label, error = password_error.read_only()) {
                        PasswordField(
                            value = confirm_password,
                            placeholder = confirm_pw_placeholder,
                            leading_icon = None,
                            invalid = pw_invalid,
                            input_attrs = make_enc_attrs(),
                        ) {}
                    }
                    Show(when = move || format.get().supports_filename_encryption()) {
                        Checkbox(
                            checked = encrypt_names_checked,
                            disabled = encrypt_names_disabled,
                            label = i18n::text_untracked("archive-compress-encrypt-filenames"),
                        ) {}
                    }
                }
            }
            DialogFooter {
                DialogActions(
                    primary_label = confirm_label,
                    primary_icon = IconName::FileArchive,
                    cancel_label = cancel_label,
                    on_decision = decision_cb,
                )
            }
        }
    })
}

#[cfg(test)]
mod tests;
