//! Basic file properties editor tab (file name, owner, group, location, favorite).

use std::{
    cell::RefCell,
    ffi::{OsStr, OsString},
    path::PathBuf,
    rc::Rc,
};

use gds::i18n;
use gds::ui::feedback::tooltip::HintTooltipProps;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Owner, RwSignal};
use zgui::view::{FrameHandle, current_host, events, install_stylesheet, request_frame};
use zgui::vocab::{ImeEvent, Key, Modifiers, NamedKey};
use zgui::{css, view};
use zgui_ui::{CheckboxProps, Checked, InputProps, LabelProps};
#[cfg(unix)]
use zgui_ui::{SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps};
use zgui_ui_primitives::Binding;

use crate::entities::file::directory::Entry;
use crate::entities::location::Location;
#[cfg(unix)]
use crate::features::file_operations::ownership::{
    self, FileIdentity, IdentityOption, OwnershipChange,
};
use crate::features::file_operations::{history, rename};

use super::editor::{BasicSaveOutcome, CommittedRename, OwnershipOutcome, TabPhase};
use crate::pages::workspace::{
    navigation::Navigator,
    operations::Lifecycle,
    state::context::{Context, WeakContext},
};

const BASIC_SHEET: &str = "gds-files-basic-editor";

const BASIC_CSS: &str = css!(
    r#"
    .gds-files-basic-editor {
        display: flex;
        flex-direction: column;
        gap: 10px;
        width: 100%;
        min-width: 0;
    }

    .gds-files-basic-field {
        display: flex;
        flex-direction: column;
        gap: 4px;
        flex: 1 1 0%;
        min-width: 0;
    }

    .gds-files-basic-label,
    .gds-files-basic-label.zui-label {
        font-size: var(--gds-text-xs, 12px);
        font-weight: 500;
        line-height: 16px;
        color: var(--gds-muted-foreground);
    }

    .gds-files-basic-input.zui-field {
        width: 100%;
        height: 34px;
        box-sizing: border-box;
    }

    .gds-files-basic-ownership {
        display: flex;
        flex-direction: row;
        gap: 12px;
        width: 100%;
        min-width: 0;
    }

    .gds-files-basic-field .gds-files-basic-select,
    .gds-files-basic-field .zui-select,
    .gds-files-basic-field .zui-select__trigger {
        display: flex;
        flex-direction: row;
        align-items: center;
        justify-content: space-between;
        width: 100%;
        min-width: 0;
        height: 34px;
        min-height: 34px;
        padding: 0 10px;
        background-color: var(--gds-content);
        color: var(--gds-foreground);
        border: 1px solid var(--gds-outline);
        border-radius: var(--gds-radius-control, 6px);
        box-shadow: none;
        outline: none;
        box-sizing: border-box;
        font-size: var(--gds-text-sm, 14px);
    }

    .gds-files-basic-field .gds-files-basic-select:focus,
    .gds-files-basic-field .gds-files-basic-select:focus-visible,
    .gds-files-basic-field .zui-select:focus,
    .gds-files-basic-field .zui-select:focus-visible,
    .gds-files-basic-field .zui-select__trigger:focus,
    .gds-files-basic-field .zui-select__trigger:focus-visible {
        border-color: var(--gds-primary);
        box-shadow: none;
        outline: none;
    }

    .gds-files-basic-select-value {
        flex: 1 1 0%;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        text-align: left;
    }

    .gds-files-basic-location {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 8px;
        width: 100%;
        min-width: 0;
        min-height: 20px;
        padding-top: 2px;
    }

    .gds-files-basic-location__label {
        flex: none;
        font-size: var(--gds-text-xs, 12px);
        font-weight: 500;
        line-height: 18px;
        color: var(--gds-muted-foreground);
    }

    .gds-files-basic-location__path-wrap {
        display: flex;
        flex-direction: row;
        align-items: center;
        flex: 1 1 0%;
        min-width: 0;
    }

    .gds-files-basic-location__path-wrap .zui-tooltip__trigger {
        display: flex;
        flex-direction: row;
        align-items: center;
        width: 100%;
        max-width: 100%;
        min-width: 0;
        overflow: hidden;
    }

    .gds-files-basic-location__path {
        display: block;
        width: 100%;
        min-width: 0;
        font-size: var(--gds-text-xs, 12px);
        line-height: 18px;
        color: var(--gds-foreground);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .gds-files-basic-favorite {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 8px;
        height: 22px;
    }

    .gds-files-basic-error {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-error);
    }
    "#
);

fn install_basic_stylesheet() {
    if current_host().is_some() {
        install_stylesheet(BASIC_SHEET, BASIC_CSS);
    }
}

#[cfg(unix)]
fn format_owner_label(uid: u32, base: String, euid: u32) -> String {
    if uid == euid {
        gds::t_untracked!("owner-you", name = base)
    } else {
        base
    }
}

enum BasicSaveError {
    RenameExists(String),
    RenameName(rename::NameError),
    RenameFailed(String),
    #[cfg(unix)]
    OwnershipFailed {
        message: String,
        identity_lost: bool,
    },
}

impl BasicSaveError {
    fn localize(&self) -> String {
        match self {
            Self::RenameExists(name) => {
                gds::t_untracked!("rename-target-exists", name = name.clone())
            }
            Self::RenameName(err) => i18n::text_untracked(err.label_id()),
            Self::RenameFailed(error) => gds::t_untracked!("rename-failed", error = error.clone()),
            #[cfg(unix)]
            Self::OwnershipFailed { message, .. } => {
                gds::t_untracked!("details-basic-ownership-failed", error = message.clone())
            }
        }
    }
}

struct BasicWorkResult {
    renamed: Option<rename::Renamed>,
    #[cfg(unix)]
    committed_identity: Option<FileIdentity>,
    outcome: Result<(), BasicSaveError>,
}

struct BasicEditorInner {
    ctx: WeakContext,
    owner: Owner,
    path: RefCell<PathBuf>,
    #[cfg(unix)]
    identity: RefCell<Option<FileIdentity>>,
    parent_display: String,
    can_rename: bool,
    original_name: RefCell<String>,
    name_draft: RwSignal<String, LocalStorage>,
    name_input_ref: NodeRef,
    composing: RwSignal<bool, LocalStorage>,
    original_favorite: RefCell<bool>,
    favorite: RwSignal<bool, LocalStorage>,
    #[cfg(unix)]
    original_uid: RefCell<Option<u32>>,
    #[cfg(unix)]
    original_gid: RefCell<Option<u32>>,
    #[cfg(unix)]
    selected_uid: RwSignal<Option<u32>, LocalStorage>,
    #[cfg(unix)]
    selected_gid: RwSignal<Option<u32>, LocalStorage>,
    #[cfg(unix)]
    owner_options: RwSignal<Vec<IdentityOption>, LocalStorage>,
    #[cfg(unix)]
    group_options: RwSignal<Vec<IdentityOption>, LocalStorage>,
    #[cfg(unix)]
    can_change_owner: RwSignal<bool, LocalStorage>,
    #[cfg(unix)]
    can_change_group: RwSignal<bool, LocalStorage>,
    phase: RwSignal<TabPhase, LocalStorage>,
    pending_focus: RefCell<Option<FrameHandle>>,
}

#[derive(Clone)]
pub(super) struct BasicEditor(Rc<BasicEditorInner>);

impl BasicEditor {
    pub(super) fn new(
        ctx: &Context,
        owner: &Owner,
        path: PathBuf,
        entry: Option<&Entry>,
        auto_focus: bool,
    ) -> Self {
        let parent_display = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| path.display().to_string());

        let (initial_name, can_rename) = match (path.parent(), path.file_name()) {
            (Some(parent), Some(raw)) if !parent.as_os_str().is_empty() => match raw.to_str() {
                Some(utf8) => (utf8.to_owned(), true),
                None => (raw.to_string_lossy().into_owned(), false),
            },
            (_, Some(raw)) => (raw.to_string_lossy().into_owned(), false),
            (_, None) => (path.display().to_string(), false),
        };

        let initial_favorite =
            ctx.read_untracked(|state| state.places.is_favorite(Location::from(path.as_path())));

        #[cfg(unix)]
        let (seed_uid, seed_owners) = match entry.and_then(|e| e.details.owner.as_ref()) {
            Some(owner) => {
                let label = if owner.is_current_user {
                    gds::t_untracked!("owner-you", name = owner.label().into_owned())
                } else {
                    owner.label().into_owned()
                };
                (
                    Some(owner.uid),
                    vec![IdentityOption {
                        id: owner.uid,
                        label,
                    }],
                )
            }
            None => (None, Vec::new()),
        };

        #[cfg(unix)]
        let (seed_gid, seed_groups) = match entry.and_then(|e| e.details.group.as_ref()) {
            Some(group) => (
                Some(group.gid),
                vec![IdentityOption {
                    id: group.gid,
                    label: group.label().into_owned(),
                }],
            ),
            None => (None, Vec::new()),
        };
        #[cfg(not(unix))]
        let _ = entry;

        let initial_phase = if cfg!(unix) {
            TabPhase::Loading
        } else {
            TabPhase::Ready { error: None }
        };

        let editor = owner.with(|| {
            Self(Rc::new(BasicEditorInner {
                ctx: ctx.downgrade(),
                owner: owner.clone(),
                path: RefCell::new(path.clone()),
                #[cfg(unix)]
                identity: RefCell::new(None),
                parent_display,
                can_rename,
                original_name: RefCell::new(initial_name.clone()),
                name_draft: RwSignal::new_local(initial_name),
                name_input_ref: NodeRef::new(),
                composing: RwSignal::new_local(false),
                original_favorite: RefCell::new(initial_favorite),
                favorite: RwSignal::new_local(initial_favorite),
                #[cfg(unix)]
                original_uid: RefCell::new(seed_uid),
                #[cfg(unix)]
                original_gid: RefCell::new(seed_gid),
                #[cfg(unix)]
                selected_uid: RwSignal::new_local(seed_uid),
                #[cfg(unix)]
                selected_gid: RwSignal::new_local(seed_gid),
                #[cfg(unix)]
                owner_options: RwSignal::new_local(seed_owners),
                #[cfg(unix)]
                group_options: RwSignal::new_local(seed_groups),
                #[cfg(unix)]
                can_change_owner: RwSignal::new_local(false),
                #[cfg(unix)]
                can_change_group: RwSignal::new_local(false),
                phase: RwSignal::new_local(initial_phase),
                pending_focus: RefCell::new(None),
            }))
        });

        #[cfg(unix)]
        editor.load_unix_ownership(ctx, path, auto_focus);
        #[cfg(not(unix))]
        if auto_focus {
            editor.focus();
        }

        editor
    }

    #[cfg(unix)]
    fn load_unix_ownership(&self, ctx: &Context, path: PathBuf, auto_focus: bool) {
        let weak = Rc::downgrade(&self.0);
        ctx.blocking(
            "Read file ownership",
            move || ownership::read(&path).map_err(|err| err.to_string()),
            move |_, result| {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let editor = Self(inner);
                let _ = editor.0.phase.try_set(TabPhase::Ready { error: None });
                if let Ok(loaded) = result {
                    let owners = loaded
                        .owners
                        .into_iter()
                        .map(|opt| IdentityOption {
                            id: opt.id,
                            label: format_owner_label(opt.id, opt.label, loaded.euid),
                        })
                        .collect();
                    *editor.0.identity.borrow_mut() = Some(loaded.identity);
                    *editor.0.original_uid.borrow_mut() = Some(loaded.uid);
                    *editor.0.original_gid.borrow_mut() = Some(loaded.gid);
                    let _ = editor.0.owner_options.try_set(owners);
                    let _ = editor.0.group_options.try_set(loaded.groups);
                    let _ = editor.0.selected_uid.try_set(Some(loaded.uid));
                    let _ = editor.0.selected_gid.try_set(Some(loaded.gid));
                    let _ = editor.0.can_change_owner.try_set(loaded.can_change_owner);
                    let _ = editor.0.can_change_group.try_set(loaded.can_change_group);
                }
                if auto_focus {
                    editor.focus();
                }
            },
        );
    }

    #[cfg(unix)]
    pub(super) fn identity_untracked(&self) -> Option<FileIdentity> {
        *self.0.identity.borrow()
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

    fn set_error(&self, message: Option<String>) {
        let _ = self.0.phase.try_set(TabPhase::Ready { error: message });
    }

    fn name_changed_untracked(&self) -> bool {
        self.0.can_rename
            && self
                .0
                .name_draft
                .try_get_untracked()
                .is_some_and(|draft| draft != *self.0.original_name.borrow())
    }

    #[cfg(unix)]
    fn ownership_changes_untracked(&self) -> (Option<u32>, Option<u32>) {
        let next_uid = self
            .0
            .can_change_owner
            .try_get_untracked()
            .unwrap_or(false)
            .then(|| self.0.selected_uid.try_get_untracked().flatten())
            .flatten()
            .filter(|uid| Some(*uid) != *self.0.original_uid.borrow());
        let next_gid = self
            .0
            .can_change_group
            .try_get_untracked()
            .unwrap_or(false)
            .then(|| self.0.selected_gid.try_get_untracked().flatten())
            .flatten()
            .filter(|gid| Some(*gid) != *self.0.original_gid.borrow());
        (next_uid, next_gid)
    }

    fn favorite_changed_untracked(&self) -> bool {
        self.0
            .favorite
            .try_get_untracked()
            .is_some_and(|fav| fav != *self.0.original_favorite.borrow())
    }

    pub(super) fn has_changes_untracked(&self) -> bool {
        let ownership_changed = {
            #[cfg(unix)]
            {
                let (uid, gid) = self.ownership_changes_untracked();
                uid.is_some() || gid.is_some()
            }
            #[cfg(not(unix))]
            {
                false
            }
        };
        self.name_changed_untracked() || ownership_changed || self.favorite_changed_untracked()
    }

    /// Purely lexical draft validation on the UI thread; authoritative target-exists and
    /// atomic no-replace checks execute off-thread inside `rename::Request::execute`.
    pub(super) fn validate_draft(&self) -> Result<(), ()> {
        if !self.name_changed_untracked() {
            self.set_error(None);
            return Ok(());
        }
        let Some(draft) = self.0.name_draft.try_get_untracked() else {
            return Err(());
        };
        let original = self.0.original_name.borrow().clone();
        if let Err(err) = rename::validate_name(&draft, OsStr::new(&original)) {
            self.set_error(Some(i18n::text_untracked(err.label_id())));
            return Err(());
        }
        self.set_error(None);
        Ok(())
    }

    pub(super) fn focus(&self) {
        if !self.0.can_rename {
            return;
        }
        if self.0.name_input_ref.is_bound() {
            self.0.name_input_ref.focus();
            return;
        }
        let weak = Rc::downgrade(&self.0);
        let handle = self.0.owner.with(|| {
            request_frame(move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.name_input_ref.focus();
                }
            })
        });
        *self.0.pending_focus.borrow_mut() = Some(handle);
    }

    pub(super) fn save_result(&self, on_done: impl FnOnce(BasicSaveOutcome) + 'static) {
        if self.is_saving_untracked() || !self.has_changes_untracked() {
            on_done(BasicSaveOutcome::unchanged());
            return;
        }
        if self.validate_draft().is_err() {
            on_done(BasicSaveOutcome {
                renamed: None,
                favorite_updated: false,
                rename_failed: true,
                ownership: OwnershipOutcome::Unchanged,
            });
            return;
        }

        let Some(ctx) = self.0.ctx.upgrade() else {
            on_done(BasicSaveOutcome {
                renamed: None,
                favorite_updated: false,
                rename_failed: true,
                ownership: OwnershipOutcome::Unchanged,
            });
            return;
        };

        let source_path = self.0.path.borrow().clone();
        let new_name = self
            .name_changed_untracked()
            .then(|| self.0.name_draft.try_get_untracked())
            .flatten();
        let want_favorite = self
            .0
            .favorite
            .try_get_untracked()
            .unwrap_or_else(|| *self.0.original_favorite.borrow());
        let was_favorite = *self.0.original_favorite.borrow();
        #[cfg(unix)]
        let (target_uid, target_gid) = self.ownership_changes_untracked();
        #[cfg(unix)]
        let loaded_identity = *self.0.identity.borrow();

        let needs_fs_work = new_name.is_some() || {
            #[cfg(unix)]
            {
                target_uid.is_some() || target_gid.is_some()
            }
            #[cfg(not(unix))]
            {
                false
            }
        };

        if !needs_fs_work {
            let mut favorite_updated = false;
            if want_favorite != was_favorite {
                ctx.update(|state| {
                    state
                        .places
                        .set_favorite(Location::from(source_path.as_path()), want_favorite);
                });
                ctx.save_places();
                Navigator(&ctx).refresh_location(&Location::Favorites);
                *self.0.original_favorite.borrow_mut() = want_favorite;
                favorite_updated = true;
            }
            on_done(BasicSaveOutcome {
                renamed: None,
                favorite_updated,
                rename_failed: false,
                ownership: OwnershipOutcome::Unchanged,
            });
            return;
        }

        let _ = self.0.phase.try_set(TabPhase::Saving);
        let weak = Rc::downgrade(&self.0);
        let done = RefCell::new(Some(Box::new(on_done) as Box<dyn FnOnce(BasicSaveOutcome)>));

        let src_for_work = source_path.clone();
        ctx.blocking(
            "Update basic file properties",
            move || -> Result<BasicWorkResult, String> {
                let mut renamed = None;
                let mut active_path = src_for_work.clone();
                #[cfg(unix)]
                let mut active_identity = loaded_identity;

                if let Some(name) = new_name {
                    let request = rename::Request {
                        source: src_for_work,
                        name: OsString::from(name),
                    };
                    match request.execute() {
                        Ok(outcome) => {
                            active_path = outcome.destination.clone();
                            #[cfg(unix)]
                            {
                                active_identity = ownership::identity_of(&active_path).ok();
                            }
                            renamed = Some(outcome);
                        }
                        Err(error) => {
                            let failure = match error {
                                rename::Error::Exists { name, .. } => {
                                    BasicSaveError::RenameExists(name)
                                }
                                rename::Error::Name(err) => BasicSaveError::RenameName(err),
                                other => BasicSaveError::RenameFailed(other.to_string()),
                            };
                            return Ok(BasicWorkResult {
                                renamed: None,
                                #[cfg(unix)]
                                committed_identity: None,
                                outcome: Err(failure),
                            });
                        }
                    }
                }

                #[cfg(unix)]
                if (target_uid.is_some() || target_gid.is_some())
                    && let Err(err) = ownership::save(
                        &active_path,
                        OwnershipChange {
                            uid: target_uid,
                            gid: target_gid,
                            expected: active_identity,
                        },
                    )
                {
                    let identity_lost = err.is_identity_failure();
                    return Ok(BasicWorkResult {
                        renamed,
                        committed_identity: if identity_lost { None } else { active_identity },
                        outcome: Err(BasicSaveError::OwnershipFailed {
                            message: err.to_string(),
                            identity_lost,
                        }),
                    });
                }

                Ok(BasicWorkResult {
                    renamed,
                    #[cfg(unix)]
                    committed_identity: active_identity,
                    outcome: Ok(()),
                })
            },
            move |ctx, result| {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let editor = Self(inner);

                let work = match result {
                    Ok(work) => work,
                    Err(message) => {
                        editor.set_error(Some(message));
                        if let Some(cb) = done.borrow_mut().take() {
                            cb(BasicSaveOutcome {
                                renamed: None,
                                favorite_updated: false,
                                rename_failed: true,
                                ownership: OwnershipOutcome::Unchanged,
                            });
                        }
                        return;
                    }
                };

                #[cfg(unix)]
                if work.committed_identity.is_some() || work.renamed.is_some() {
                    *editor.0.identity.borrow_mut() = work.committed_identity;
                }

                let committed_rename = if let Some(renamed) = work.renamed {
                    let dest = renamed.destination.clone();
                    if let Some(name) = dest.file_name().and_then(OsStr::to_str) {
                        *editor.0.original_name.borrow_mut() = name.to_owned();
                    }
                    *editor.0.path.borrow_mut() = dest.clone();
                    if let Some(expected) = renamed.snapshot {
                        Lifecycle(ctx).record_history(history::Entry::new(
                            history::Kind::Rename,
                            vec![history::Step::Move {
                                source: dest.clone(),
                                destination: source_path.clone(),
                                expected,
                            }],
                        ));
                    }
                    Some(CommittedRename {
                        path: dest,
                        #[cfg(unix)]
                        identity: work.committed_identity,
                    })
                } else {
                    None
                };

                let final_path = committed_rename
                    .as_ref()
                    .map_or_else(|| source_path.clone(), |r| r.path.clone());
                let mut favorite_updated = false;
                if want_favorite != was_favorite || (committed_rename.is_some() && was_favorite) {
                    ctx.update(|state| {
                        if committed_rename.is_some() && was_favorite {
                            state
                                .places
                                .set_favorite(Location::from(source_path.as_path()), false);
                        }
                        state
                            .places
                            .set_favorite(Location::from(final_path.as_path()), want_favorite);
                    });
                    ctx.save_places();
                    Navigator(ctx).refresh_location(&Location::Favorites);
                    *editor.0.original_favorite.borrow_mut() = want_favorite;
                    favorite_updated = true;
                }

                let outcome = match work.outcome {
                    Ok(()) => {
                        let ownership_outcome = {
                            #[cfg(unix)]
                            {
                                let mut saved_any = false;
                                if let Some(uid) = target_uid {
                                    *editor.0.original_uid.borrow_mut() = Some(uid);
                                    saved_any = true;
                                }
                                if let Some(gid) = target_gid {
                                    *editor.0.original_gid.borrow_mut() = Some(gid);
                                    saved_any = true;
                                }
                                if saved_any {
                                    OwnershipOutcome::Saved
                                } else {
                                    OwnershipOutcome::Unchanged
                                }
                            }
                            #[cfg(not(unix))]
                            {
                                OwnershipOutcome::Unchanged
                            }
                        };
                        editor.set_error(None);
                        BasicSaveOutcome {
                            renamed: committed_rename,
                            favorite_updated,
                            rename_failed: false,
                            ownership: ownership_outcome,
                        }
                    }
                    Err(err) => {
                        let message = err.localize();
                        editor.set_error(Some(message));
                        match err {
                            BasicSaveError::RenameExists(_)
                            | BasicSaveError::RenameName(_)
                            | BasicSaveError::RenameFailed(_) => BasicSaveOutcome {
                                renamed: committed_rename,
                                favorite_updated,
                                rename_failed: true,
                                ownership: OwnershipOutcome::Unchanged,
                            },
                            #[cfg(unix)]
                            BasicSaveError::OwnershipFailed { identity_lost, .. } => {
                                BasicSaveOutcome {
                                    renamed: committed_rename,
                                    favorite_updated,
                                    rename_failed: false,
                                    ownership: OwnershipOutcome::Failed { identity_lost },
                                }
                            }
                        }
                    }
                };

                if let Some(cb) = done.borrow_mut().take() {
                    cb(outcome);
                }
            },
        );
    }

    pub(super) fn fields(&self, on_enter_submit: impl Fn() + 'static) -> AnyView {
        install_basic_stylesheet();
        let name_draft = self.0.name_draft;
        let name_input_ref = self.0.name_input_ref;
        let composing_sig = self.0.composing;
        let phase_sig = self.0.phase;
        let can_rename = self.0.can_rename;
        let name_label_ref = NodeRef::new();

        let saving_sig =
            Signal::derive_local(move || phase_sig.try_with(TabPhase::is_saving).unwrap_or(false));
        let name_disabled = Signal::derive_local(move || !can_rename || saving_sig.get());
        let name_invalid = Signal::derive_local(move || {
            phase_sig
                .try_with(|phase| phase.error().is_some())
                .unwrap_or(false)
        });
        let submit = Rc::new(on_enter_submit);

        #[cfg(unix)]
        let ownership_view = {
            let selected_uid = self.0.selected_uid;
            let selected_gid = self.0.selected_gid;
            let owner_options = self.0.owner_options;
            let group_options = self.0.group_options;
            let can_change_owner = self.0.can_change_owner;
            let can_change_group = self.0.can_change_group;

            let owner_label_ref = NodeRef::new();
            let group_label_ref = NodeRef::new();

            let owner_disabled = Signal::derive_local(move || {
                !phase_sig.try_with(TabPhase::is_ready).unwrap_or(false)
                    || !can_change_owner.try_get().unwrap_or(false)
            });
            let group_disabled = Signal::derive_local(move || {
                !phase_sig.try_with(TabPhase::is_ready).unwrap_or(false)
                    || !can_change_group.try_get().unwrap_or(false)
            });

            let owner_value = Signal::derive_local(move || {
                selected_uid
                    .try_get()
                    .flatten()
                    .map(|id| id.to_string())
                    .unwrap_or_default()
            });
            let group_value = Signal::derive_local(move || {
                selected_gid
                    .try_get()
                    .flatten()
                    .map(|id| id.to_string())
                    .unwrap_or_default()
            });

            let owner_display = Signal::derive_local(move || {
                let current = selected_uid.try_get().flatten();
                owner_options
                    .try_with(|opts| {
                        current
                            .and_then(|id| opts.iter().find(|opt| opt.id == id))
                            .map(|opt| opt.label.clone())
                            .or_else(|| current.map(|id| id.to_string()))
                            .unwrap_or_else(|| "—".to_owned())
                    })
                    .unwrap_or_else(|| "—".to_owned())
            });
            let group_display = Signal::derive_local(move || {
                let current = selected_gid.try_get().flatten();
                group_options
                    .try_with(|opts| {
                        current
                            .and_then(|id| opts.iter().find(|opt| opt.id == id))
                            .map(|opt| opt.label.clone())
                            .or_else(|| current.map(|id| id.to_string()))
                            .unwrap_or_else(|| "—".to_owned())
                    })
                    .unwrap_or_else(|| "—".to_owned())
            });

            Some(AnyView::new(view! {
                row(class = "gds-files-basic-ownership") {
                    column(class = "gds-files-basic-field") {
                        Label(
                            node_ref = owner_label_ref,
                            class = "gds-files-basic-label",
                        ) {{move || i18n::text("permissions-owner")}}
                        Select(
                            value = Binding::controlled(owner_value, move |next: String| {
                                if let Ok(id) = next.parse::<u32>() {
                                    let _ = selected_uid.try_set(Some(id));
                                    let _ = phase_sig.try_set(TabPhase::Ready { error: None });
                                }
                            })
                        ) {
                            SelectTrigger(
                                class = "gds-files-basic-select",
                                disabled = owner_disabled,
                                label = i18n::text_untracked("permissions-owner"),
                                labelled_by = Some(owner_label_ref),
                            ) {
                                text(class = "gds-files-basic-select-value") {{move || owner_display.get()}}
                            }
                            SelectContent {
                                for opt in move || owner_options.try_get().unwrap_or_default(), key = |opt| (opt.id, opt.label.clone()) {
                                    SelectItem(value = opt.id.to_string()) {{opt.label}}
                                }
                            }
                        }
                    }
                    column(class = "gds-files-basic-field") {
                        Label(
                            node_ref = group_label_ref,
                            class = "gds-files-basic-label",
                        ) {{move || i18n::text("permissions-group")}}
                        Select(
                            value = Binding::controlled(group_value, move |next: String| {
                                if let Ok(id) = next.parse::<u32>() {
                                    let _ = selected_gid.try_set(Some(id));
                                    let _ = phase_sig.try_set(TabPhase::Ready { error: None });
                                }
                            })
                        ) {
                            SelectTrigger(
                                class = "gds-files-basic-select",
                                disabled = group_disabled,
                                label = i18n::text_untracked("permissions-group"),
                                labelled_by = Some(group_label_ref),
                            ) {
                                text(class = "gds-files-basic-select-value") {{move || group_display.get()}}
                            }
                            SelectContent {
                                for opt in move || group_options.try_get().unwrap_or_default(), key = |opt| (opt.id, opt.label.clone()) {
                                    SelectItem(value = opt.id.to_string()) {{opt.label}}
                                }
                            }
                        }
                    }
                }
            }))
        };
        #[cfg(not(unix))]
        let ownership_view: Option<AnyView> = None;

        let fav_sig = self.0.favorite;
        let fav_ref = NodeRef::new();
        let fav_label_ref = NodeRef::new();
        let fav_checked = Binding::controlled(
            Signal::derive_local(move || {
                if fav_sig.try_get().unwrap_or(false) {
                    Checked::Yes
                } else {
                    Checked::No
                }
            }),
            move |next| {
                let _ = fav_sig.try_set(matches!(next, Checked::Yes));
            },
        );
        let name_value = Signal::derive_local(move || name_draft.try_get().unwrap_or_default());
        let parent_text = self.0.parent_display.clone();
        let parent_tooltip = self.0.parent_display.clone();

        AnyView::new(view! {
            column(class = "gds-files-basic-editor") {
                column(class = "gds-files-basic-field") {
                    Label(
                        node_ref = name_label_ref,
                        control = name_input_ref,
                        class = "gds-files-basic-label",
                    ) {{move || i18n::text("details-basic-name")}}
                    Input(
                        node_ref = name_input_ref,
                        class = "gds-files-basic-input",
                        label = i18n::text_untracked("details-basic-name"),
                        disabled = name_disabled,
                        invalid = name_invalid,
                        value = Binding::controlled(name_value, move |next: String| {
                            let _ = name_draft.try_set(next);
                            let _ = phase_sig.try_set(TabPhase::Ready { error: None });
                        }),
                        on:ime_start = move |_| {
                            let _ = composing_sig.try_set(true);
                        },
                        on:ime_preedit = move |ev: &mut EventCx<'_, events::ImePreedit>| {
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
                        on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                            if composing_sig.try_get_untracked().unwrap_or(false) {
                                return;
                            }
                            if ev.key == Key::Named(NamedKey::Enter) && ev.modifiers == Modifiers::NONE {
                                ev.prevent_default();
                                ev.stop_propagation();
                                submit();
                            }
                        }
                    )
                }
                {ownership_view}
                row(class = "gds-files-basic-location") {
                    text(class = "gds-files-basic-location__label") {{move || i18n::text("details-basic-location")}}
                    box(class = "gds-files-basic-location__path-wrap") {
                        HintTooltip(text = parent_tooltip) {
                            text(class = "gds-files-basic-location__path") {{parent_text}}
                        }
                    }
                }
                row(class = "gds-files-basic-favorite") {
                    Checkbox(
                        node_ref = fav_ref,
                        checked = fav_checked,
                        disabled = saving_sig,
                        labelled_by = fav_label_ref,
                    )
                    Label(node_ref = fav_label_ref, control = fav_ref) {{move || i18n::text("details-basic-favorite")}}
                }
                {(!can_rename).then(|| AnyView::new(view! {
                    text(class = "gds-files-basic-label") {{move || i18n::text("details-basic-non-utf8-name")}}
                }))}
                {move || {
                    phase_sig
                        .try_with(|phase| phase.error().map(str::to_owned))
                        .flatten()
                        .map(|err| {
                            view! {
                                text(class = "gds-files-basic-error") {{err}}
                            }
                            .into_view()
                        })
                }}
            }
        })
    }
}
