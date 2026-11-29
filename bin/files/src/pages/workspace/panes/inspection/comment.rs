//! Comment tab editor backed by FreeDesktop `user.xdg.comment` extended attributes.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gds::{i18n, service::file_tags};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Owner, RwSignal, Signal};
use zgui::view::{FrameHandle, current_host, install_stylesheet, request_frame};
use zgui::vocab::{Key, Modifiers, NamedKey};
use zgui::{css, view};
use zgui_ui::TextareaProps;
use zgui_ui_primitives::Binding;

#[cfg(unix)]
use crate::features::file_operations::ownership::{self, FileIdentity};
use crate::pages::workspace::state::context::{Context, WeakContext};

use super::editor::{StepOutcome, TabPhase};

const COMMENT_SHEET: &str = "gds-files-comment-editor";

const COMMENT_CSS: &str = css!(
    r#"
    .gds-files-comment-editor {
        display: flex;
        flex-direction: column;
        gap: 8px;
        width: 100%;
        min-width: 0;
    }

    .gds-files-comment-editor__textarea.zui-textarea {
        height: 176px;
        min-height: 176px;
        max-height: 176px;
        box-sizing: border-box;
        overflow-y: auto;
    }

    .gds-files-comment-editor__hint {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
        min-height: 16px;
    }

    .gds-files-comment-editor__error {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-error);
    }
    "#
);

fn install_comment_stylesheet() {
    if current_host().is_some() {
        install_stylesheet(COMMENT_SHEET, COMMENT_CSS);
    }
}

struct CommentEditorInner {
    ctx: WeakContext,
    owner: Owner,
    path: RefCell<PathBuf>,
    input_ref: NodeRef,
    draft: RwSignal<String, LocalStorage>,
    original: RefCell<Option<String>>,
    phase: RwSignal<TabPhase, LocalStorage>,
    composing: RwSignal<bool, LocalStorage>,
    pending_focus: RefCell<Option<FrameHandle>>,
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
                input_ref: NodeRef::new(),
                draft: RwSignal::new_local(String::new()),
                original: RefCell::new(None),
                phase: RwSignal::new_local(TabPhase::Loading),
                composing: RwSignal::new_local(false),
                pending_focus: RefCell::new(None),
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
                        let _ = editor.0.phase.try_set(TabPhase::Ready { error: None });
                        if auto_focus {
                            editor.focus();
                        }
                    }
                    Err(message) => {
                        let _ = editor.0.phase.try_set(TabPhase::Unavailable(message));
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
        self.available_untracked() && self.normalized_draft() != *self.0.original.borrow()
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

    pub(super) fn save_result(
        &self,
        #[cfg(unix)] expected_identity: Option<FileIdentity>,
        on_done: impl FnOnce(StepOutcome) + 'static,
    ) {
        if !self.available_untracked() || self.is_saving_untracked() {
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

        let _ = self.0.phase.try_set(TabPhase::Saving);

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
                        let _ = editor.0.phase.try_set(TabPhase::Ready { error: None });
                        if let Some(callback) = done.borrow_mut().take() {
                            callback(StepOutcome::Saved);
                        }
                    }
                    Err(message) => {
                        let _ = editor.0.phase.try_set(TabPhase::Ready {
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

    pub(super) fn fields(&self, on_enter_submit: impl Fn() + 'static) -> AnyView {
        install_comment_stylesheet();
        let phase_sig = self.0.phase;
        let draft = self.0.draft;
        let composing = self.0.composing;
        let input_ref = self.0.input_ref;
        let submit = Rc::new(on_enter_submit);
        let disabled =
            Signal::derive_local(move || !phase_sig.try_with(TabPhase::is_ready).unwrap_or(false));
        let invalid = Signal::derive_local(move || {
            phase_sig
                .try_with(|phase| phase.error().is_some())
                .unwrap_or(false)
        });
        let draft_value = Signal::derive_local(move || draft.try_get().unwrap_or_default());

        AnyView::new(view! {
            column(class = "gds-files-comment-editor") {
                Textarea(
                    node_ref = input_ref,
                    class = "gds-files-comment-editor__textarea",
                    value = Binding::controlled(
                        draft_value,
                        move |next: String| {
                            let _ = draft.try_set(next);
                            let _ = phase_sig.try_set(TabPhase::Ready { error: None });
                        },
                    ),
                    placeholder = i18n::text("details-comment-placeholder"),
                    disabled = disabled,
                    invalid = invalid,
                    on:ime_start = move |_| {
                        let _ = composing.try_set(true);
                    },
                    on:ime_preedit = move |ev: &mut zgui::view::EventCx<'_, zgui::view::events::ImePreedit>| {
                        let _ = composing.try_set(ev.is_composing());
                    },
                    on:ime_commit = move |_| {
                        let _ = composing.try_set(false);
                    },
                    on:ime_end = move |_| {
                        let _ = composing.try_set(false);
                    },
                    on:key_down = move |ev: &mut zgui::view::EventCx<'_, zgui::view::events::KeyDown>| {
                        if ev.repeat || composing.try_get_untracked().unwrap_or(false) {
                            return;
                        }
                        if ev.key == Key::Named(NamedKey::Enter)
                            && ev.modifiers == Modifiers::CONTROL
                        {
                            ev.prevent_default();
                            ev.stop_propagation();
                            submit();
                        }
                    },
                ) {}
                {move || match phase_sig.try_get() {
                    Some(TabPhase::Unavailable(err)) | Some(TabPhase::Ready { error: Some(err) }) => {
                        AnyView::new(view! {
                            text(class = "gds-files-comment-editor__error") {{err}}
                        })
                    }
                    Some(TabPhase::Loading) => AnyView::new(view! {
                        text(class = "gds-files-comment-editor__hint") {{i18n::text("loading")}}
                    }),
                    Some(TabPhase::Saving) | Some(TabPhase::Ready { error: None }) | None => {
                        AnyView::new(view! {
                            text(class = "gds-files-comment-editor__hint") {
                                {i18n::text("details-comment-hint")}
                            }
                        })
                    }
                }}
            }
        })
    }
}
