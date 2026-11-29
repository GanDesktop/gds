//! Chip creation, removal and draft typing share the original editing history.

mod history;

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gds::i18n;
use gds::service::file_tags;
use gds::ui::button::ButtonSize;
use gds::ui::feedback::tooltip::HintTooltipProps;
use gds::ui::{IconButtonProps, IconName};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Owner, RwSignal, Signal};
use zgui::view::{FrameHandle, current_host, install_stylesheet, request_frame};
use zgui::vocab::{ImeEvent, Key, Modifiers, NamedKey};
use zgui::{css, view};
use zgui_ui::InputProps;
use zgui_ui_primitives::Binding;

#[cfg(unix)]
use crate::features::file_operations::ownership::{self, FileIdentity};
use crate::pages::workspace::state::context::{Context, WeakContext};

use super::editor::{StepOutcome, TabPhase};
use history::{History, Snapshot};

const TAGS_SHEET: &str = "gds-files-workspace-tags";

const TAGS_CSS: &str = css!(
    r#"
    .gds-files-tag-editor {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }

    .gds-files-tag-editor__field {
        display: flex;
        flex-direction: row;
        flex-wrap: wrap;
        align-items: center;
        align-content: flex-start;
        gap: 6px;
        min-height: 176px;
        max-height: 184px;
        align-content: flex-start;
        overflow-y: auto;
        padding: 8px;
        border-radius: 6px;
        border: 1px solid var(--gds-border);
        background: var(--gds-content-bg, var(--gds-surface));
        cursor: text;
        box-sizing: border-box;
    }

    .gds-files-tag-editor__field:focus-within {
        border-color: var(--gds-primary);
    }

    .gds-files-tag-editor__field[data-invalid="true"] {
        border-color: var(--gds-error);
    }

    .gds-files-tag-editor__field[data-disabled="true"] {
        opacity: 0.6;
        cursor: default;
    }

    .gds-files-tag-chip-wrap {
        display: inline-flex;
        max-width: 100%;
    }

    .gds-files-tag-chip-wrap .zui-tooltip__trigger {
        display: inline-flex;
        max-width: 100%;
    }

    .gds-files-tag-chip {
        display: inline-flex;
        flex-direction: row;
        align-items: center;
        height: 24px;
        max-width: 240px;
        gap: 4px;
        padding: 0 3px 0 8px;
        border-radius: 4px;
        background: var(--gds-surface);
        border: 1px solid var(--gds-border);
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-foreground);
        box-sizing: border-box;
    }

    .gds-files-tag-chip__label {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        min-width: 0;
    }

    .gds-files-tag-chip__remove.zui-button.gds-icon-button {
        width: 18px;
        height: 18px;
        min-width: 18px;
        min-height: 18px;
        padding: 0;
    }

    .gds-files-tag-editor__inline-input.zui-input,
    .gds-files-tag-editor__inline-input {
        flex: 1 1 112px;
        min-width: 112px;
        height: 24px;
        min-height: 24px;
        padding: 0 4px;
        border: none !important;
        background: transparent !important;
        box-shadow: none !important;
        outline: none !important;
        font-size: var(--gds-text-sm, 14px);
    }

    .gds-files-tag-editor__status {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
    }

    .gds-files-tag-editor__error {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-error);
    }
    "#
);

fn install_tags_stylesheet() {
    if current_host().is_some() {
        install_stylesheet(TAGS_SHEET, TAGS_CSS);
    }
}

pub(super) fn parse_draft_tags(raw: &str) -> Result<Vec<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let parts = file_tags::decode(trimmed.as_bytes()).map_err(|err| err.to_string())?;
    let mut parsed = Vec::with_capacity(parts.len());
    for part in parts {
        let candidate = part.trim();
        if candidate.is_empty() {
            continue;
        }
        file_tags::validate(candidate).map_err(|err| err.to_string())?;
        if !parsed.iter().any(|existing| existing == candidate) {
            parsed.push(candidate.to_owned());
        }
    }
    Ok(parsed)
}

struct TagEditorInner {
    ctx: WeakContext,
    owner: Owner,
    path: RefCell<PathBuf>,
    input_ref: NodeRef,
    draft: RwSignal<String, LocalStorage>,
    tags: RwSignal<Vec<String>, LocalStorage>,
    original: RefCell<Vec<String>>,
    history: RefCell<History>,
    phase: RwSignal<TabPhase, LocalStorage>,
    composing: RwSignal<bool, LocalStorage>,
    pending_focus: RefCell<Option<FrameHandle>>,
}

#[derive(Clone)]
pub(super) struct TagEditor(Rc<TagEditorInner>);

impl TagEditor {
    pub(super) fn new(ctx: &Context, owner: &Owner, path: PathBuf, auto_focus: bool) -> Self {
        let inner = owner.with(|| {
            Rc::new(TagEditorInner {
                ctx: ctx.downgrade(),
                owner: owner.clone(),
                path: RefCell::new(path.clone()),
                input_ref: NodeRef::new(),
                draft: RwSignal::new_local(String::new()),
                tags: RwSignal::new_local(Vec::new()),
                original: RefCell::new(Vec::new()),
                history: RefCell::new(History::default()),
                phase: RwSignal::new_local(TabPhase::Loading),
                composing: RwSignal::new_local(false),
                pending_focus: RefCell::new(None),
            })
        });
        let editor = Self(inner);
        let weak = Rc::downgrade(&editor.0);
        let read_path = path;
        let symlink_warning = i18n::text_untracked("permissions-symlink");
        ctx.blocking(
            "Read file tags",
            move || {
                let metadata =
                    std::fs::symlink_metadata(&read_path).map_err(|err| err.to_string())?;
                if !metadata.is_file() && !metadata.is_dir() {
                    return Err(symlink_warning);
                }
                file_tags::read(&read_path).map_err(|err| err.to_string())
            },
            move |_, result| {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let target = Self(inner);
                match result {
                    Ok(loaded) => {
                        *target.0.original.borrow_mut() = loaded.clone();
                        *target.0.history.borrow_mut() = History::with_tags(loaded.clone());
                        let _ = target.0.tags.try_set(loaded);
                        let _ = target.0.phase.try_set(TabPhase::Ready { error: None });
                        if auto_focus {
                            target.focus();
                        }
                    }
                    Err(message) => {
                        let _ = target.0.phase.try_set(TabPhase::Unavailable(message));
                    }
                }
            },
        );
        editor
    }

    fn editable(&self) -> bool {
        self.0
            .phase
            .try_with_untracked(TabPhase::is_ready)
            .unwrap_or(false)
    }

    pub(super) fn set_path(&self, path: PathBuf) {
        *self.0.path.borrow_mut() = path;
    }

    pub(super) fn is_loading(&self) -> bool {
        self.0.phase.try_with(TabPhase::is_loading).unwrap_or(false)
    }

    pub(super) fn is_saving(&self) -> bool {
        self.0.phase.try_with(TabPhase::is_saving).unwrap_or(false)
    }

    pub(super) fn is_saving_untracked(&self) -> bool {
        self.0
            .phase
            .try_with_untracked(TabPhase::is_saving)
            .unwrap_or(false)
    }

    pub(super) fn available(&self) -> bool {
        self.0.phase.try_with(TabPhase::is_ready).unwrap_or(false)
    }

    pub(super) fn available_untracked(&self) -> bool {
        self.0
            .phase
            .try_with_untracked(TabPhase::is_ready)
            .unwrap_or(false)
    }

    pub(super) fn has_changes_untracked(&self) -> bool {
        let tags_changed = self
            .0
            .tags
            .try_get_untracked()
            .is_some_and(|tags| tags != *self.0.original.borrow());
        let draft_non_empty = self
            .0
            .draft
            .try_get_untracked()
            .is_some_and(|draft| !draft.trim().is_empty());
        self.available_untracked() && (tags_changed || draft_non_empty)
    }

    pub(super) fn validate_and_commit_draft(&self) -> Result<(), ()> {
        if !self.editable() {
            return Ok(());
        }
        self.add().map(|_| ()).map_err(|_| ())
    }

    pub(super) fn focus(&self) {
        if self.0.input_ref.is_bound() {
            self.0.input_ref.focus();
            return;
        }
        let weak = Rc::downgrade(&self.0);
        let handle = self.0.owner.with(|| {
            request_frame(move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.input_ref.focus();
                }
            })
        });
        *self.0.pending_focus.borrow_mut() = Some(handle);
    }

    fn record_input(&self, value: String) {
        let _ = self.0.draft.try_set(value.clone());
        if !self.editable() || self.0.composing.try_get_untracked().unwrap_or(false) {
            return;
        }
        let selection = self
            .0
            .input_ref
            .selection()
            .unwrap_or(value.len()..value.len());
        let tags = self.0.tags.try_get_untracked().unwrap_or_default();
        {
            let mut history = self.0.history.borrow_mut();
            history.record(
                Snapshot {
                    tags,
                    draft: value,
                    selection,
                    reversed: false,
                },
                true,
            );
        }
        let _ = self.0.phase.try_set(TabPhase::Ready { error: None });
    }

    fn restore_snapshot(&self, snapshot: Snapshot) {
        let _ = self.0.tags.try_set(snapshot.tags);
        let _ = self.0.draft.try_set(snapshot.draft.clone());
        self.0.input_ref.set_value(&snapshot.draft);
        self.0.input_ref.set_selection(snapshot.selection);
        let _ = self.0.phase.try_set(TabPhase::Ready { error: None });
    }

    fn add(&self) -> Result<bool, String> {
        if !self.editable() {
            return Ok(false);
        }
        let raw = self.0.draft.try_get_untracked().unwrap_or_default();
        let parsed = match parse_draft_tags(&raw) {
            Ok(parsed) => parsed,
            Err(msg) => {
                let _ = self.0.phase.try_set(TabPhase::Ready {
                    error: Some(msg.clone()),
                });
                return Err(msg);
            }
        };
        if parsed.is_empty() {
            let _ = self.0.draft.try_set(String::new());
            self.0.input_ref.set_value("");
            self.0.input_ref.set_selection(0..0);
            self.0.history.borrow_mut().break_typing();
            return Ok(false);
        }
        let mut tags = self.0.tags.try_get_untracked().unwrap_or_default();
        for candidate in parsed {
            if !tags.iter().any(|existing| existing == &candidate) {
                tags.push(candidate);
            }
        }
        {
            let mut history = self.0.history.borrow_mut();
            history.record(
                Snapshot {
                    tags: tags.clone(),
                    draft: String::new(),
                    selection: 0..0,
                    reversed: false,
                },
                false,
            );
        }
        let _ = self.0.tags.try_set(tags);
        let _ = self.0.draft.try_set(String::new());
        self.0.input_ref.set_value("");
        self.0.input_ref.set_selection(0..0);
        let _ = self.0.phase.try_set(TabPhase::Ready { error: None });
        Ok(true)
    }

    fn remove(&self, tag: &str) {
        if !self.editable() {
            return;
        }
        let mut tags = self.0.tags.try_get_untracked().unwrap_or_default();
        let before = tags.len();
        tags.retain(|item| item != tag);
        if tags.len() == before {
            return;
        }
        let draft = self.0.draft.try_get_untracked().unwrap_or_default();
        let selection = self
            .0
            .input_ref
            .selection()
            .unwrap_or(draft.len()..draft.len());
        {
            let mut history = self.0.history.borrow_mut();
            history.record(
                Snapshot {
                    tags: tags.clone(),
                    draft,
                    selection,
                    reversed: false,
                },
                false,
            );
        }
        let _ = self.0.tags.try_set(tags);
        let _ = self.0.phase.try_set(TabPhase::Ready { error: None });
    }

    fn handle_key(&self, event: &mut zgui::view::EventCx<'_, zgui::view::events::KeyDown>) {
        if self.0.composing.try_get_untracked().unwrap_or(false) || !self.editable() {
            return;
        }
        let modifiers = event.modifiers;
        let has_chord = modifiers.contains(Modifiers::CONTROL)
            && !modifiers.contains(Modifiers::ALT)
            && !modifiers.contains(Modifiers::META);

        if has_chord && let Key::Character(ch) = &event.key {
            let redo = if ch.eq_ignore_ascii_case("z") {
                modifiers.contains(Modifiers::SHIFT)
            } else {
                ch.eq_ignore_ascii_case("y") && !modifiers.contains(Modifiers::SHIFT)
            };
            if ch.eq_ignore_ascii_case("z") || (redo && ch.eq_ignore_ascii_case("y")) {
                let next = self.0.history.borrow_mut().step(redo).cloned();
                if let Some(snapshot) = next {
                    self.restore_snapshot(snapshot);
                }
                event.prevent_default();
                event.stop_propagation();
                return;
            }
        }

        if !modifiers.is_empty() {
            return;
        }

        match &event.key {
            Key::Named(NamedKey::Enter) => {
                let _ = self.add();
                event.prevent_default();
                event.stop_propagation();
            }
            Key::Named(NamedKey::Backspace) => {
                if self
                    .0
                    .draft
                    .try_get_untracked()
                    .is_some_and(|draft| draft.is_empty())
                    && let Some(last) = self
                        .0
                        .tags
                        .try_get_untracked()
                        .and_then(|tags| tags.last().cloned())
                {
                    self.remove(&last);
                    event.prevent_default();
                    event.stop_propagation();
                }
            }
            Key::Named(
                NamedKey::ArrowLeft | NamedKey::ArrowRight | NamedKey::Home | NamedKey::End,
            ) => {
                self.0.history.borrow_mut().break_typing();
            }
            _ => {}
        }
    }

    pub(super) fn save_result(
        &self,
        #[cfg(unix)] expected_identity: Option<FileIdentity>,
        on_done: impl FnOnce(StepOutcome) + 'static,
    ) {
        if !self.editable() {
            on_done(StepOutcome::Unchanged);
            return;
        }
        if self.add().is_err() {
            on_done(StepOutcome::Failed { committed: false });
            return;
        }
        let Some(ctx) = self.0.ctx.upgrade() else {
            on_done(StepOutcome::Failed { committed: false });
            return;
        };
        let original = self.0.original.borrow().clone();
        let edited = self.0.tags.try_get_untracked().unwrap_or_default();
        if edited == original {
            on_done(StepOutcome::Unchanged);
            return;
        }
        let save_path = self.0.path.borrow().clone();
        let weak = Rc::downgrade(&self.0);

        let _ = self.0.phase.try_set(TabPhase::Saving);

        let done = RefCell::new(Some(Box::new(on_done) as Box<dyn FnOnce(StepOutcome)>));
        ctx.blocking(
            "Save file tags",
            move || {
                #[cfg(unix)]
                if let Some(expected) = expected_identity {
                    let actual =
                        ownership::identity_of(&save_path).map_err(|err| err.to_string())?;
                    if actual != expected {
                        return Err(ownership::Error::IdentityChanged.to_string());
                    }
                }
                file_tags::apply_edit(&save_path, &original, &edited)
                    .map(|()| edited)
                    .map_err(|err| err.to_string())
            },
            move |_ctx, result| {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let target = Self(inner);
                match result {
                    Ok(saved) => {
                        *target.0.original.borrow_mut() = saved;
                        let _ = target.0.phase.try_set(TabPhase::Ready { error: None });
                        if let Some(callback) = done.borrow_mut().take() {
                            callback(StepOutcome::Saved);
                        }
                    }
                    Err(message) => {
                        let _ = target.0.phase.try_set(TabPhase::Ready {
                            error: Some(message),
                        });
                        if let Some(callback) = done.borrow_mut().take() {
                            callback(StepOutcome::Failed { committed: false });
                        }
                    }
                }
            },
        );
    }

    fn chip(&self, tag: String) -> AnyView {
        let tooltip_tag = tag.clone();
        let display = tag.clone();
        let remove_tag = tag;
        let editor = self.clone();
        let disabled = Signal::derive_local(move || editor.is_saving());
        let remove_editor = self.clone();

        AnyView::new(view! {
            box(class = "gds-files-tag-chip-wrap") {
                HintTooltip(text = tooltip_tag) {
                    row(
                        class = "gds-files-tag-chip",
                        on:click = |ev: &mut zgui::view::EventCx<'_, zgui::view::events::Click>| {
                            ev.stop_propagation();
                        },
                    ) {
                        text(class = "gds-files-tag-chip__label") {{display}}
                        IconButton(
                            icon = IconName::X,
                            label = i18n::text("tags-remove"),
                            size = ButtonSize::IconXs,
                            disabled = disabled,
                            class = "gds-files-tag-chip__remove",
                            on:click = move |ev: &mut zgui::view::EventCx<'_, zgui::view::events::Click>| {
                                ev.stop_propagation();
                                remove_editor.remove(&remove_tag);
                                remove_editor.focus();
                            },
                        )
                    }
                }
            }
        })
    }

    pub(super) fn fields(&self) -> AnyView {
        install_tags_stylesheet();
        let tags_sig = self.0.tags;
        let draft_sig = self.0.draft;
        let phase_sig = self.0.phase;
        let composing_sig = self.0.composing;
        let input_ref = self.0.input_ref;

        let disabled =
            Signal::derive_local(move || !phase_sig.try_with(TabPhase::is_ready).unwrap_or(false));
        let invalid = Signal::derive_local(move || {
            phase_sig
                .try_with(|phase| phase.error().is_some())
                .unwrap_or(false)
        });
        let draft_value = Signal::derive_local(move || draft_sig.try_get().unwrap_or_default());

        let chips_editor = self.clone();
        let input_editor = self.clone();
        let key_editor = self.clone();
        let field_focus_editor = self.clone();

        AnyView::new(view! {
            column(class = "gds-files-tag-editor") {
                box(
                    class = "gds-files-tag-editor__field",
                    attr:data-invalid = move || invalid.get().then(|| "true".to_owned()),
                    attr:data-disabled = move || disabled.get().then(|| "true".to_owned()),
                    on:click = move |_| {
                        if !disabled.get_untracked() {
                            field_focus_editor.focus();
                        }
                    },
                ) {
                    {move || {
                        tags_sig
                            .try_get()
                            .unwrap_or_default()
                            .into_iter()
                            .map(|tag| chips_editor.chip(tag))
                            .collect::<Vec<_>>()
                    }}
                    Input(
                        class = "gds-files-tag-editor__inline-input",
                        node_ref = input_ref,
                        placeholder = i18n::text("tags-add-placeholder"),
                        disabled = disabled,
                        invalid = invalid,
                        value = Binding::controlled(draft_value, move |next| {
                            input_editor.record_input(next);
                        }),
                        on:ime_start = move |_| {
                            let _ = composing_sig.try_set(true);
                        },
                        on:ime_preedit = move |ev| {
                            let active = match &**ev {
                                ImeEvent::Preedit { text, .. } => !text.is_empty(),
                                _ => ev.is_composing(),
                            };
                            let _ = composing_sig.try_set(active);
                        },
                        on:ime_commit = move |_| {
                            let _ = composing_sig.try_set(false);
                        },
                        on:ime_end = move |_| {
                            let _ = composing_sig.try_set(false);
                        },
                        on:key_down = move |ev| key_editor.handle_key(ev),
                    )
                }
                {move || match phase_sig.try_get() {
                    Some(TabPhase::Loading) => Some(AnyView::new(view! {
                        text(class = "gds-files-tag-editor__status") {{i18n::text("tags-loading")}}
                    })),
                    Some(TabPhase::Saving) => Some(AnyView::new(view! {
                        text(class = "gds-files-tag-editor__status") {{i18n::text("tags-saving")}}
                    })),
                    Some(TabPhase::Unavailable(err)) | Some(TabPhase::Ready { error: Some(err) }) => {
                        Some(AnyView::new(view! {
                            text(class = "gds-files-tag-editor__error") {{err}}
                        }))
                    }
                    Some(TabPhase::Ready { error: None }) | None => None,
                }}
            }
        })
    }
}
