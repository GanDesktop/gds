//! Comment tab editor backed by FreeDesktop `user.xdg.comment` extended attributes.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gds::ui::field::TextareaFieldProps;
use gds::{i18n, service::file_tags};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Owner, RwSignal, Signal};
use zgui::view::{current_host, install_stylesheet};
use zgui::vocab::{Key, Modifiers, NamedKey};
use zgui::{include_css, view};
use zgui_ui_primitives::Binding;

#[cfg(unix)]
use crate::features::file_operations::ownership::{self, FileIdentity};
use crate::pages::workspace::{
    panes::ImeComposition,
    state::context::{Context, WeakContext},
};

use super::editor::{StepOutcome, TabPhase};
use super::tab::{DeferredFocus, TabPhaseSignal, phase_feedback_view};

const COMMENT_SHEET: &str = "gds-files-comment-editor";

const COMMENT_CSS: &str = include_css!("comment.css");

fn install_comment_stylesheet() {
    if current_host().is_some() {
        install_stylesheet(COMMENT_SHEET, COMMENT_CSS);
    }
}

struct CommentEditorInner {
    ctx: WeakContext,
    owner: Owner,
    path: RefCell<PathBuf>,
    focus: DeferredFocus,
    draft: RwSignal<String, LocalStorage>,
    original: RefCell<Option<String>>,
    phase: TabPhaseSignal,
    ime: ImeComposition,
}

#[derive(Clone)]
pub(super) struct CommentEditor(Rc<CommentEditorInner>);

impl CommentEditor {
    pub(super) fn new(ctx: &Context, owner: &Owner, path: PathBuf, auto_focus: bool) -> Self {
        let editor = owner.with(|| {
            Self(Rc::new(CommentEditorInner {
                ctx: ctx.downgrade(),
                owner: owner.clone(),
                path: RefCell::new(path),
                focus: DeferredFocus::new(),
                draft: RwSignal::new_local(String::new()),
                original: RefCell::new(None),
                phase: TabPhaseSignal::new(TabPhase::Loading),
                ime: ImeComposition::new(),
            }))
        });
        editor.load(auto_focus);
        editor
    }

    pub(super) fn set_path(&self, path: PathBuf) {
        *self.0.path.borrow_mut() = path;
    }

    fn load(&self, auto_focus: bool) {
        let Some(ctx) = self.0.ctx.upgrade() else {
            return;
        };
        let path = self.0.path.borrow().clone();
        let weak = Rc::downgrade(&self.0);
        let symlink_warning = i18n::text_untracked("permissions-symlink");
        ctx.blocking(
            "Read file comment",
            move || {
                let metadata = std::fs::symlink_metadata(&path).map_err(|err| err.to_string())?;
                if !metadata.is_file() && !metadata.is_dir() {
                    return Err(symlink_warning);
                }
                file_tags::read_comment(&path).map_err(|err| err.to_string())
            },
            move |_ctx, result| {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let editor = Self(inner);
                match result {
                    Ok(comment) => {
                        *editor.0.original.borrow_mut() = comment.clone();
                        let _ = editor.0.draft.try_set(comment.unwrap_or_default());
                        editor.0.phase.set_ready();
                        if auto_focus {
                            editor.focus();
                        }
                    }
                    Err(message) => {
                        editor.0.phase.set_unavailable(message);
                    }
                }
            },
        );
    }

    fn normalized_draft(&self) -> Option<String> {
        let draft = self.0.draft.try_get_untracked().unwrap_or_default();
        let trimmed = draft.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    pub(super) fn phase(&self) -> TabPhaseSignal {
        self.0.phase
    }

    pub(super) fn has_changes_untracked(&self) -> bool {
        self.0.phase.is_ready_untracked() && self.normalized_draft() != *self.0.original.borrow()
    }

    pub(super) fn focus(&self) {
        self.0.focus.focus(&self.0.owner);
    }

    pub(super) fn save_result(
        &self,
        #[cfg(unix)] expected_identity: Option<FileIdentity>,
        on_done: impl FnOnce(StepOutcome) + 'static,
    ) {
        if !self.0.phase.is_ready_untracked() || self.0.phase.is_saving_untracked() {
            on_done(StepOutcome::Unchanged);
            return;
        }
        let normalized = self.normalized_draft();
        if normalized == *self.0.original.borrow() {
            on_done(StepOutcome::Unchanged);
            return;
        }
        let Some(ctx) = self.0.ctx.upgrade() else {
            on_done(StepOutcome::Failed { committed: false });
            return;
        };
        let save_path = self.0.path.borrow().clone();
        let write_value = normalized.clone();
        let weak = Rc::downgrade(&self.0);

        self.0.phase.set_saving();

        let done = RefCell::new(Some(Box::new(on_done) as Box<dyn FnOnce(StepOutcome)>));
        ctx.blocking(
            "Write file comment",
            move || {
                #[cfg(unix)]
                if let Some(expected) = expected_identity {
                    let actual =
                        ownership::identity_of(&save_path).map_err(|err| err.to_string())?;
                    if actual != expected {
                        return Err(ownership::Error::IdentityChanged.to_string());
                    }
                }
                file_tags::write_comment(&save_path, write_value.as_deref())
                    .map_err(|err| err.to_string())
            },
            move |_ctx, result| {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let editor = Self(inner);
                match result {
                    Ok(()) => {
                        *editor.0.original.borrow_mut() = normalized;
                        editor.0.phase.set_ready();
                        if let Some(callback) = done.borrow_mut().take() {
                            callback(StepOutcome::Saved);
                        }
                    }
                    Err(message) => {
                        editor.0.phase.set_error(Some(message));
                        if let Some(callback) = done.borrow_mut().take() {
                            callback(StepOutcome::Failed { committed: false });
                        }
                    }
                }
            },
        );
    }

    pub(super) fn fields(&self, on_enter_submit: impl Fn() + 'static) -> AnyView {
        install_comment_stylesheet();
        let phase = self.0.phase;
        let draft = self.0.draft;
        let ime = self.0.ime.clone();
        ime.reset();
        let input_ref = self.0.focus.node();
        let submit = Rc::new(on_enter_submit);
        let key_attrs = ime.key_down_attrs(move |ev| {
            if !ev.repeat
                && ev.key == Key::Named(NamedKey::Enter)
                && ev.modifiers == Modifiers::CONTROL
            {
                ev.prevent_default();
                ev.stop_propagation();
                submit();
            }
        });
        let disabled = phase.not_ready_signal();
        let invalid = phase.invalid_signal();
        let draft_value = Signal::derive_local(move || draft.try_get().unwrap_or_default());

        AnyView::new(view! {
            column(class = "gds-files-comment-editor") {
                TextareaField(
                    node_ref = input_ref,
                    class = "gds-files-comment-editor__textarea",
                    value = Binding::controlled(
                        draft_value,
                        move |next: String| {
                            let _ = draft.try_set(next);
                            phase.set_ready();
                        },
                    ),
                    placeholder = i18n::text("details-comment-placeholder"),
                    disabled = disabled,
                    invalid = invalid,
                    {..key_attrs},
                ) {}
                {phase_feedback_view(
                    phase,
                    "gds-files-comment-editor__error",
                    "gds-files-comment-editor__hint",
                    Some("loading"),
                    None,
                    Some("details-comment-hint"),
                )}
            }
        })
    }
}
