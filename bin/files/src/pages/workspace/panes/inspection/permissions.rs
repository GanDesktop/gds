//! POSIX file and directory permission editor tab.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gds::i18n;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Owner, RwSignal, Signal};
use zgui::view::{current_host, install_stylesheet};
use zgui::{css, view};
use zgui_ui::{CheckboxProps, Checked, LabelProps};
use zgui_ui_primitives::Binding;

use crate::entities::file::directory::{Entry, EntryKind};
use crate::features::file_operations::{
    ownership::{self, FileIdentity},
    permissions::{self, ApplyOutcome},
};

use super::editor::{StepOutcome, TabPhase};
use crate::pages::workspace::{
    operations::Lifecycle,
    state::context::{Context, WeakContext},
};

const PERMISSIONS_SHEET: &str = "gds-files-workspace-permissions";

const PERMISSIONS_CSS: &str = css!(
    r#"
    .gds-files-permissions-grid {
        display: flex;
        flex-direction: column;
        gap: 12px;
        width: 100%;
        min-width: 0;
    }

    .gds-files-permissions-table {
        display: flex;
        flex-direction: column;
        width: 100%;
        border: 1px solid var(--gds-border);
        border-radius: var(--gds-radius-control, 8px);
        background: var(--gds-surface-container-low, transparent);
        overflow: hidden;
    }

    .gds-files-permissions-row {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 12px;
        padding: 11px 14px;
        border-bottom: 1px solid var(--gds-border);
    }

    .gds-files-permissions-row--last {
        border-bottom: none;
    }

    .gds-files-permissions-row__title {
        width: 68px;
        flex-shrink: 0;
        font-size: var(--gds-text-xs, 12px);
        font-weight: 500;
        color: var(--gds-muted-foreground);
    }

    .gds-files-permissions-row__checks {
        display: flex;
        flex-direction: row;
        flex-wrap: wrap;
        align-items: center;
        gap: 16px;
        flex: 1 1 0%;
        min-width: 0;
    }

    .gds-files-permissions-check {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 6px;
    }

    .gds-files-permissions-recursive {
        display: flex;
        flex-direction: column;
        gap: 4px;
        min-height: 44px;
    }

    .gds-files-permissions-note {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
    }

    .gds-files-permissions-error {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-error);
    }
    "#
);

fn install_permissions_stylesheet() {
    if current_host().is_some() {
        install_stylesheet(PERMISSIONS_SHEET, PERMISSIONS_CSS);
    }
}

fn format_cancelled_message(succeeded: usize, failed: usize) -> String {
    let base = i18n::text_untracked("remote-cancelled");
    if failed > 0 {
        let partial = gds::t_untracked!("permissions-partial", succeeded, failed);
        format!("{base} {partial}")
    } else if succeeded > 0 {
        let count = i18n::count_untracked("item-count", succeeded);
        format!("{base} ({count})")
    } else {
        base
    }
}

struct PermissionEditorInner {
    ctx: WeakContext,
    path: RefCell<PathBuf>,
    directory: RwSignal<bool, LocalStorage>,
    mode: RwSignal<u32, LocalStorage>,
    original_mode: RefCell<u32>,
    recursive: RwSignal<bool, LocalStorage>,
    phase: RwSignal<TabPhase, LocalStorage>,
}

#[derive(Clone)]
pub(super) struct PermissionEditor(Rc<PermissionEditorInner>);

impl PermissionEditor {
    pub(super) fn new(ctx: &Context, owner: &Owner, entry: Entry) -> Self {
        let directory = entry.kind == EntryKind::Directory;
        let is_symlink = entry.kind == EntryKind::SymbolicLink;
        let initial_mode = entry
            .details
            .permissions
            .as_ref()
            .map_or(0o644, |perms| perms.mode);
        let initial_phase = if is_symlink {
            TabPhase::Unavailable(i18n::text_untracked("permissions-symlink"))
        } else {
            TabPhase::Loading
        };
        let editor = owner.with(|| {
            Self(Rc::new(PermissionEditorInner {
                ctx: ctx.downgrade(),
                path: RefCell::new(entry.path.clone()),
                directory: RwSignal::new_local(directory),
                mode: RwSignal::new_local(initial_mode),
                original_mode: RefCell::new(initial_mode),
                recursive: RwSignal::new_local(false),
                phase: RwSignal::new_local(initial_phase),
            }))
        });

        if !is_symlink {
            editor.load(ctx);
        }
        editor
    }

    pub(super) fn from_path(ctx: &Context, owner: &Owner, path: PathBuf) -> Self {
        let editor = owner.with(|| {
            Self(Rc::new(PermissionEditorInner {
                ctx: ctx.downgrade(),
                path: RefCell::new(path),
                directory: RwSignal::new_local(false),
                mode: RwSignal::new_local(0o644),
                original_mode: RefCell::new(0o644),
                recursive: RwSignal::new_local(false),
                phase: RwSignal::new_local(TabPhase::Loading),
            }))
        });
        editor.load(ctx);
        editor
    }

    pub(super) fn set_path(&self, path: PathBuf) {
        *self.0.path.borrow_mut() = path;
    }

    #[cfg(test)]
    pub(super) fn path_for_test(&self) -> PathBuf {
        self.0.path.borrow().clone()
    }

    fn load(&self, ctx: &Context) {
        let weak = Rc::downgrade(&self.0);
        let read_path = self.0.path.borrow().clone();
        let symlink_warning = i18n::text_untracked("permissions-symlink");
        ctx.blocking(
            "Read file permissions",
            move || {
                let meta = std::fs::symlink_metadata(&read_path).map_err(|err| err.to_string())?;
                if meta.file_type().is_symlink() {
                    return Err(symlink_warning);
                }
                let is_dir = meta.is_dir();
                let mode = permissions::read(&read_path).map_err(|err| err.to_string())?;
                Ok((mode, is_dir))
            },
            move |_, result| {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let target = Self(inner);
                match result {
                    Ok((mode, is_dir)) => {
                        let _ = target.0.directory.try_set(is_dir);
                        let _ = target.0.mode.try_set(mode);
                        *target.0.original_mode.borrow_mut() = mode;
                        let _ = target.0.phase.try_set(TabPhase::Ready { error: None });
                    }
                    Err(message) => {
                        let _ = target.0.phase.try_set(TabPhase::Unavailable(message));
                    }
                }
            },
        );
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

    pub(super) fn can_save(&self) -> bool {
        self.0.phase.try_with(TabPhase::is_ready).unwrap_or(false)
    }

    fn can_save_untracked(&self) -> bool {
        self.0
            .phase
            .try_with_untracked(TabPhase::is_ready)
            .unwrap_or(false)
    }

    pub(super) fn has_changes_untracked(&self) -> bool {
        let mode_changed = self
            .0
            .mode
            .try_get_untracked()
            .is_some_and(|mode| (mode & 0o777) != (*self.0.original_mode.borrow() & 0o777));
        let recursive_checked = self.0.directory.try_get_untracked().unwrap_or(false)
            && self.0.recursive.try_get_untracked().unwrap_or(false);
        self.can_save_untracked() && (mode_changed || recursive_checked)
    }

    pub(super) fn save_result(
        &self,
        expected_identity: Option<FileIdentity>,
        on_done: impl FnOnce(StepOutcome) + 'static,
    ) {
        if !self.can_save_untracked() {
            on_done(StepOutcome::Unchanged);
            return;
        }
        let Some(ctx) = self.0.ctx.upgrade() else {
            on_done(StepOutcome::Failed { committed: false });
            return;
        };
        let path = self.0.path.borrow().clone();
        // `permissions::save` and `permissions::apply_cancellable` read fstat and preserve
        // all high bits (`!0o777`, including `0o7000` setuid/setgid/sticky) while applying `access`.
        let access = self
            .0
            .mode
            .try_get_untracked()
            .unwrap_or_else(|| *self.0.original_mode.borrow())
            & 0o777;
        let recursive = self.0.directory.try_get_untracked().unwrap_or(false)
            && self.0.recursive.try_get_untracked().unwrap_or(false);
        let weak = Rc::downgrade(&self.0);

        let _ = self.0.phase.try_set(TabPhase::Saving);

        let done = RefCell::new(Some(Box::new(on_done) as Box<dyn FnOnce(StepOutcome)>));
        if recursive {
            let Some(lease) =
                Lifecycle(&ctx).acquire_operation(&i18n::text_untracked("permissions-saving"))
            else {
                let _ = self.0.phase.try_set(TabPhase::Ready { error: None });
                if let Some(cb) = done.borrow_mut().take() {
                    cb(StepOutcome::Failed { committed: false });
                }
                return;
            };
            let cancel = lease.token();
            ctx.blocking(
                "Apply recursive permissions",
                move || {
                    if let Some(expected) = expected_identity {
                        let actual =
                            ownership::identity_of(&path).map_err(|err| err.to_string())?;
                        if actual != expected {
                            return Err(ownership::Error::IdentityChanged.to_string());
                        }
                    }
                    Ok(permissions::apply_cancellable(&path, access, true, &cancel))
                },
                move |ctx, result| {
                    lease.finish();
                    let Some(inner) = weak.upgrade() else {
                        return;
                    };
                    let target = Self(inner);
                    match result {
                        Ok(ApplyOutcome::Completed {
                            succeeded,
                            failures,
                        }) => {
                            if failures.is_empty() {
                                *target.0.original_mode.borrow_mut() = access;
                                let _ = target.0.recursive.try_set(false);
                                let _ = target.0.phase.try_set(TabPhase::Ready { error: None });
                                if let Some(cb) = done.borrow_mut().take() {
                                    cb(StepOutcome::Saved);
                                }
                            } else {
                                for failure in &failures {
                                    tracing::warn!(
                                        path = %failure.path.display(),
                                        error = %failure.error,
                                        "recursive permission update failed"
                                    );
                                }
                                let failed = failures.len();
                                let msg =
                                    gds::t_untracked!("permissions-partial", succeeded, failed);
                                ctx.report_notice(msg.clone());
                                let _ =
                                    target.0.phase.try_set(TabPhase::Ready { error: Some(msg) });
                                if let Some(cb) = done.borrow_mut().take() {
                                    cb(StepOutcome::Failed {
                                        committed: succeeded > 0,
                                    });
                                }
                            }
                        }
                        Ok(ApplyOutcome::Cancelled {
                            succeeded,
                            failures,
                            root_updated,
                        }) => {
                            for failure in &failures {
                                tracing::warn!(
                                    path = %failure.path.display(),
                                    error = %failure.error,
                                    "recursive permission update failed before cancellation"
                                );
                            }
                            if root_updated {
                                *target.0.original_mode.borrow_mut() = access;
                            }
                            // Preserve the `recursive` draft so the user can retry or inspect.
                            let msg = format_cancelled_message(succeeded, failures.len());
                            ctx.report_notice(msg.clone());
                            let _ = target.0.phase.try_set(TabPhase::Ready { error: Some(msg) });
                            if let Some(cb) = done.borrow_mut().take() {
                                cb(StepOutcome::Cancelled {
                                    committed: succeeded > 0,
                                });
                            }
                        }
                        Err(err) => {
                            let _ = target.0.phase.try_set(TabPhase::Ready { error: Some(err) });
                            if let Some(cb) = done.borrow_mut().take() {
                                cb(StepOutcome::Failed { committed: false });
                            }
                        }
                    }
                },
            );
        } else {
            ctx.blocking(
                "Save file permissions",
                move || {
                    if let Some(expected) = expected_identity {
                        let actual =
                            ownership::identity_of(&path).map_err(|err| err.to_string())?;
                        if actual != expected {
                            return Err(ownership::Error::IdentityChanged.to_string());
                        }
                    }
                    permissions::save(&path, access).map_err(|err| err.to_string())
                },
                move |_ctx, result| {
                    let Some(inner) = weak.upgrade() else {
                        return;
                    };
                    let target = Self(inner);
                    match result {
                        Ok(()) => {
                            *target.0.original_mode.borrow_mut() = access;
                            let _ = target.0.phase.try_set(TabPhase::Ready { error: None });
                            if let Some(cb) = done.borrow_mut().take() {
                                cb(StepOutcome::Saved);
                            }
                        }
                        Err(err) => {
                            let _ = target.0.phase.try_set(TabPhase::Ready { error: Some(err) });
                            if let Some(cb) = done.borrow_mut().take() {
                                cb(StepOutcome::Failed { committed: false });
                            }
                        }
                    }
                },
            );
        }
    }

    fn bit_checkbox(&self, label_key: &'static str, mask: u32) -> AnyView {
        let mode_sig = self.0.mode;
        let phase_sig = self.0.phase;
        let disabled =
            Signal::derive_local(move || !phase_sig.try_with(TabPhase::is_ready).unwrap_or(false));
        let checked = Binding::controlled(
            Signal::derive_local(move || {
                if (mode_sig.try_get().unwrap_or(0) & mask) != 0 {
                    Checked::Yes
                } else {
                    Checked::No
                }
            }),
            move |next| {
                let _ = mode_sig.try_update(|bits| {
                    if matches!(next, Checked::Yes) {
                        *bits |= mask;
                    } else {
                        *bits &= !mask;
                    }
                });
            },
        );
        let box_ref = NodeRef::new();
        let label_ref = NodeRef::new();
        AnyView::new(view! {
            row(class = "gds-files-permissions-check") {
                Checkbox(
                    node_ref = box_ref,
                    checked = checked,
                    disabled = disabled,
                    labelled_by = label_ref,
                )
                Label(node_ref = label_ref, control = box_ref) {{i18n::text(label_key)}}
            }
        })
    }

    fn group(&self, title_key: &'static str, shift: u32, last: bool) -> AnyView {
        let read = self.bit_checkbox("permissions-read", 0o4 << shift);
        let write = self.bit_checkbox("permissions-write", 0o2 << shift);
        let execute = self.bit_checkbox("permissions-execute", 0o1 << shift);
        let row_class = if last {
            "gds-files-permissions-row gds-files-permissions-row--last"
        } else {
            "gds-files-permissions-row"
        };
        AnyView::new(view! {
            row(class = row_class) {
                text(class = "gds-files-permissions-row__title") {{i18n::text(title_key)}}
                row(class = "gds-files-permissions-row__checks") {
                    {read}
                    {write}
                    {execute}
                }
            }
        })
    }

    pub(super) fn fields(&self) -> AnyView {
        install_permissions_stylesheet();
        let phase_sig = self.0.phase;
        let rec_sig = self.0.recursive;
        let dir_sig = self.0.directory;

        let owner_group = self.group("permissions-owner", 6, false);
        let group_group = self.group("permissions-group", 3, false);
        let other_group = self.group("permissions-others", 0, true);

        let recursive_view = move || {
            dir_sig.try_get().unwrap_or(false).then(|| {
                let disabled = Signal::derive_local(move || {
                    !phase_sig.try_with(TabPhase::is_ready).unwrap_or(false)
                });
                let checked = Binding::controlled(
                    Signal::derive_local(move || {
                        if rec_sig.try_get().unwrap_or(false) {
                            Checked::Yes
                        } else {
                            Checked::No
                        }
                    }),
                    move |next| {
                        let _ = rec_sig.try_set(matches!(next, Checked::Yes));
                    },
                );
                let rec_ref = NodeRef::new();
                let rec_label = NodeRef::new();
                view! {
                    column(class = "gds-files-permissions-recursive") {
                        row(class = "gds-files-permissions-check") {
                            Checkbox(
                                node_ref = rec_ref,
                                checked = checked,
                                disabled = disabled,
                                labelled_by = rec_label,
                            )
                            Label(node_ref = rec_label, control = rec_ref) {{i18n::text("permissions-recursive")}}
                        }
                        {move || {
                            rec_sig.try_get().unwrap_or(false).then(|| {
                                view! {
                                    text(class = "gds-files-permissions-note") {{i18n::text("permissions-recursive-hint")}}
                                }
                                .into_view()
                            })
                        }}
                    }
                }
                .into_view()
            })
        };

        AnyView::new(view! {
            column(class = "gds-files-permissions-grid") {
                column(class = "gds-files-permissions-table") {
                    {owner_group}
                    {group_group}
                    {other_group}
                }
                {recursive_view}
                {move || match phase_sig.try_get() {
                    Some(TabPhase::Loading) => Some(AnyView::new(view! {
                        text(class = "gds-files-permissions-note") {{i18n::text("permissions-loading")}}
                    })),
                    Some(TabPhase::Saving) => Some(AnyView::new(view! {
                        text(class = "gds-files-permissions-note") {{i18n::text("permissions-saving")}}
                    })),
                    Some(TabPhase::Unavailable(err)) | Some(TabPhase::Ready { error: Some(err) }) => {
                        Some(AnyView::new(view! {
                            text(class = "gds-files-permissions-error") {{err}}
                        }))
                    }
                    Some(TabPhase::Ready { error: None }) | None => None,
                }}
            }
        })
    }
}
