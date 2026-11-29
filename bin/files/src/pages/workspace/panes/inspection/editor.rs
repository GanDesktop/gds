//! Unified tabbed properties editor dialog combining General, Tags, Permissions, and Comment.

use std::{cell::RefCell, collections::VecDeque, path::PathBuf, rc::Rc};

use gds::i18n;
use gds::ui::{IconName, IconProps};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Owner, RwSignal};
use zgui::view::{current_host, install_stylesheet};
use zgui::vocab::SharedString;
use zgui::{css, view};
use zgui_ui::{
    TabsActivation, TabsContentProps, TabsListProps, TabsListVariant, TabsProps, TabsTriggerProps,
};
use zgui_ui_primitives::Binding;

use crate::entities::file::directory::Entry;
#[cfg(unix)]
use crate::features::file_operations::ownership::FileIdentity;

#[cfg(unix)]
use super::PermissionEditor;
use super::basic::BasicEditor;
#[cfg(target_os = "linux")]
use super::comment::CommentEditor;
use super::tags::TagEditor;
use crate::pages::workspace::{
    navigation::Navigator,
    operations::Lifecycle,
    state::context::{Context, WeakContext},
};

const EDITOR_SHEET: &str = "gds-files-item-editor";

const EDITOR_CSS: &str = css!(
    r#"
    .gds-files-item-editor__tabs {
        display: flex;
        flex-direction: column;
        gap: 12px;
        width: 100%;
        min-width: 0;
    }

    .gds-files-item-editor__tabs-header {
        display: flex;
        flex-direction: row;
        align-items: center;
        width: 100%;
    }

    .gds-files-item-editor__tabs
        .gds-files-item-editor__tabs-list.zui-tabs__list[data-variant="line"] {
        display: inline-flex;
        flex-direction: row;
        align-items: center;
        height: auto;
        gap: 4px;
        padding: 0;
        border-radius: 0;
        background-color: transparent;
    }

    .gds-files-item-editor__tabs
        .gds-files-item-editor__tabs-list.zui-tabs__list[data-variant="line"]
        .gds-files-item-editor__tabs-trigger.zui-tabs__trigger {
        display: inline-flex;
        flex: 0 0 auto;
        align-items: center;
        justify-content: center;
        gap: 6px;
        height: 32px;
        padding: 0 12px;
        border: none;
        border-radius: var(--gds-radius-control, 6px);
        background-color: transparent;
        color: var(--gds-muted-foreground);
        font-size: var(--gds-text-sm, 14px);
        font-weight: 500;
        box-shadow: none;
        cursor: pointer;
        user-select: none;
        transition:
            background-color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1)),
            color var(--gds-motion-fast, 100ms) var(--gds-motion-ease-out, cubic-bezier(0, 0, 0.2, 1));
    }

    .gds-files-item-editor__tabs
        .gds-files-item-editor__tabs-list.zui-tabs__list[data-variant="line"]
        .gds-files-item-editor__tabs-trigger.zui-tabs__trigger:hover {
        background-color: var(--gds-hover);
        color: var(--gds-foreground);
    }

    .gds-files-item-editor__tabs
        .gds-files-item-editor__tabs-list.zui-tabs__list[data-variant="line"]
        .gds-files-item-editor__tabs-trigger.zui-tabs__trigger:active {
        background-color: var(--gds-pressed);
    }

    .gds-files-item-editor__tabs
        .gds-files-item-editor__tabs-list.zui-tabs__list[data-variant="line"]
        .gds-files-item-editor__tabs-trigger.zui-tabs__trigger[data-state="active"],
    .gds-files-item-editor__tabs
        .gds-files-item-editor__tabs-list.zui-tabs__list[data-variant="line"]
        .gds-files-item-editor__tabs-trigger.zui-tabs__trigger[data-state="active"]:hover,
    .gds-files-item-editor__tabs
        .gds-files-item-editor__tabs-list.zui-tabs__list[data-variant="line"]
        .gds-files-item-editor__tabs-trigger.zui-tabs__trigger[data-state="active"]:active {
        background-color: var(--gds-selection);
        color: var(--gds-selection-foreground);
        border-color: transparent;
        box-shadow: none;
    }

    .gds-files-item-editor__tabs
        .gds-files-item-editor__tabs-list.zui-tabs__list[data-variant="line"]
        .gds-files-item-editor__tabs-trigger.zui-tabs__trigger:focus:not(:focus-visible) {
        outline: none;
        box-shadow: none;
    }

    .gds-files-item-editor__tabs
        .gds-files-item-editor__tabs-list.zui-tabs__list[data-variant="line"]
        .gds-files-item-editor__tabs-trigger.zui-tabs__trigger:focus-visible {
        outline: 1px solid var(--gds-primary);
        outline-offset: -1px;
        border-color: transparent;
        box-shadow: none;
    }

    .gds-files-item-editor__tabs
        .gds-files-item-editor__tabs-list.zui-tabs__list[data-variant="line"]
        .gds-files-item-editor__tabs-trigger.zui-tabs__trigger::after,
    .gds-files-item-editor__tabs
        .gds-files-item-editor__tabs-list.zui-tabs__list[data-variant="line"]
        .gds-files-item-editor__tabs-trigger.zui-tabs__trigger[data-state="active"]::after {
        display: none;
        opacity: 0;
    }

    .gds-files-item-editor__tab-icon {
        flex: none;
    }

    .gds-files-item-editor__stage {
        display: flex;
        flex-direction: column;
        width: 100%;
        height: 216px;
        min-height: 216px;
        max-height: 216px;
        min-width: 0;
        overflow-y: auto;
        overflow-x: hidden;
    }

    .gds-files-item-editor__panel {
        display: flex;
        flex-direction: column;
        flex: 1 1 0%;
        width: 100%;
        min-width: 0;
        min-height: 0;
    }
    "#
);

fn install_editor_stylesheet() {
    if current_host().is_some() {
        install_stylesheet(EDITOR_SHEET, EDITOR_CSS);
    }
}

/// Coherent lifecycle phase shared by every Properties editor tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TabPhase {
    Loading,
    Unavailable(String),
    Ready { error: Option<String> },
    Saving,
}

impl TabPhase {
    pub(super) fn is_loading(&self) -> bool {
        matches!(self, Self::Loading)
    }

    pub(super) fn is_saving(&self) -> bool {
        matches!(self, Self::Saving)
    }

    pub(super) fn is_ready(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }

    pub(super) fn error(&self) -> Option<&str> {
        match self {
            Self::Unavailable(msg) | Self::Ready { error: Some(msg) } => Some(msg.as_str()),
            Self::Loading | Self::Ready { error: None } | Self::Saving => None,
        }
    }
}

/// Committed rename outcome carrying the new path and verified entry identity.
#[derive(Clone, Debug)]
pub(super) struct CommittedRename {
    pub path: PathBuf,
    #[cfg(unix)]
    pub identity: Option<FileIdentity>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OwnershipOutcome {
    Unchanged,
    #[cfg(unix)]
    Saved,
    #[cfg(unix)]
    Failed {
        identity_lost: bool,
    },
}

/// Structured result of saving the General/Basic tab, preserving committed renames
/// even when downstream ownership updates fail.
#[derive(Clone, Debug)]
pub(super) struct BasicSaveOutcome {
    pub renamed: Option<CommittedRename>,
    pub favorite_updated: bool,
    pub rename_failed: bool,
    pub ownership: OwnershipOutcome,
}

impl BasicSaveOutcome {
    pub(super) fn unchanged() -> Self {
        Self {
            renamed: None,
            favorite_updated: false,
            rename_failed: false,
            ownership: OwnershipOutcome::Unchanged,
        }
    }
}

/// Typed completion outcome for non-Basic tabs (Tags, Comment, Permissions).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StepOutcome {
    Saved,
    Unchanged,
    #[cfg(unix)]
    Cancelled {
        committed: bool,
    },
    Failed {
        committed: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pages::workspace) enum EditTab {
    Basic,
    Tags,
    #[cfg(unix)]
    Permissions,
    #[cfg(target_os = "linux")]
    Comment,
}

impl EditTab {
    const fn id(self) -> &'static str {
        match self {
            Self::Basic => "basic",
            Self::Tags => "tags",
            #[cfg(unix)]
            Self::Permissions => "permissions",
            #[cfg(target_os = "linux")]
            Self::Comment => "comment",
        }
    }

    const fn label_key(self) -> &'static str {
        match self {
            Self::Basic => "details-basic",
            Self::Tags => "tags-title",
            #[cfg(unix)]
            Self::Permissions => "permissions",
            #[cfg(target_os = "linux")]
            Self::Comment => "details-comment",
        }
    }

    const fn icon(self) -> IconName {
        match self {
            Self::Basic => IconName::Info,
            Self::Tags => IconName::Tag,
            #[cfg(unix)]
            Self::Permissions => IconName::Shield,
            #[cfg(target_os = "linux")]
            Self::Comment => IconName::MessageSquare,
        }
    }
}

pub(super) fn has_editable_tabs(_ctx: &Context) -> bool {
    true
}

struct SaveBatch {
    pending: VecDeque<EditTab>,
    #[cfg(unix)]
    expected_identity: Option<FileIdentity>,
    first_problem: Option<EditTab>,
    any_committed: bool,
    tags_saved: bool,
    close: Option<Box<dyn FnOnce()>>,
}

enum SavePhase {
    Idle,
    Saving(SaveBatch),
}

struct ItemEditorInner {
    ctx: WeakContext,
    /// Dedicated child reactive owner for this dialog session; cleaned up in `Drop` so signals
    /// and draft payloads never accumulate in the window owner arena.
    owner: Owner,
    original_path: PathBuf,
    current_path: RwSignal<PathBuf, LocalStorage>,
    tabs: Vec<EditTab>,
    active_tab: RwSignal<String, LocalStorage>,
    basic: BasicEditor,
    tags: Option<TagEditor>,
    #[cfg(unix)]
    permissions: Option<PermissionEditor>,
    #[cfg(target_os = "linux")]
    comment: Option<CommentEditor>,
    save_phase: RefCell<SavePhase>,
    saving: RwSignal<bool, LocalStorage>,
}

impl Drop for ItemEditorInner {
    fn drop(&mut self) {
        self.owner.cleanup();
    }
}

#[derive(Clone)]
pub(super) struct ItemEditor(Rc<ItemEditorInner>);

impl ItemEditor {
    pub(super) fn from_entry(
        ctx: &Context,
        entry: Entry,
        initial_tab: Option<EditTab>,
    ) -> Option<Self> {
        let path = entry.path.clone();
        Self::build(ctx, path, Some(entry), initial_tab)
    }

    pub(super) fn from_path(
        ctx: &Context,
        path: PathBuf,
        initial_tab: Option<EditTab>,
    ) -> Option<Self> {
        Self::build(ctx, path, None, initial_tab)
    }

    fn build(
        ctx: &Context,
        path: PathBuf,
        entry: Option<Entry>,
        initial_tab: Option<EditTab>,
    ) -> Option<Self> {
        let mut tabs = vec![EditTab::Basic];
        let include_tags = ctx.tags_enabled_untracked();
        if include_tags {
            tabs.push(EditTab::Tags);
        }
        #[cfg(unix)]
        tabs.push(EditTab::Permissions);
        #[cfg(target_os = "linux")]
        tabs.push(EditTab::Comment);

        let selected = initial_tab
            .filter(|tab| tabs.contains(tab))
            .unwrap_or(tabs[0]);

        let owner = ctx.0.owner.child();
        let basic = BasicEditor::new(
            ctx,
            &owner,
            path.clone(),
            entry.as_ref(),
            selected == EditTab::Basic,
        );
        let tags = include_tags
            .then(|| TagEditor::new(ctx, &owner, path.clone(), selected == EditTab::Tags));
        #[cfg(unix)]
        let permissions = Some(match entry {
            Some(entry) => PermissionEditor::new(ctx, &owner, entry),
            None => PermissionEditor::from_path(ctx, &owner, path.clone()),
        });
        #[cfg(not(unix))]
        let _ = entry;
        #[cfg(target_os = "linux")]
        let comment = Some(CommentEditor::new(
            ctx,
            &owner,
            path.clone(),
            selected == EditTab::Comment,
        ));

        let editor = owner.with(|| {
            Self(Rc::new(ItemEditorInner {
                ctx: ctx.downgrade(),
                owner: owner.clone(),
                original_path: path.clone(),
                current_path: RwSignal::new_local(path),
                tabs,
                active_tab: RwSignal::new_local(selected.id().to_owned()),
                basic,
                tags,
                #[cfg(unix)]
                permissions,
                #[cfg(target_os = "linux")]
                comment,
                save_phase: RefCell::new(SavePhase::Idle),
                saving: RwSignal::new_local(false),
            }))
        });

        editor.focus_tab(selected.id());
        Some(editor)
    }

    pub(super) fn dispose(&self) {
        self.0.owner.cleanup();
    }

    pub(super) fn current_path(&self) -> PathBuf {
        self.0
            .current_path
            .try_get()
            .unwrap_or_else(|| self.0.original_path.clone())
    }

    fn propagate_renamed_path(&self, new_path: PathBuf) {
        let _ = self.0.current_path.try_set(new_path.clone());
        if let Some(tags) = self.0.tags.as_ref() {
            tags.set_path(new_path.clone());
        }
        #[cfg(unix)]
        if let Some(perms) = self.0.permissions.as_ref() {
            perms.set_path(new_path.clone());
        }
        #[cfg(target_os = "linux")]
        if let Some(comment) = self.0.comment.as_ref() {
            comment.set_path(new_path);
        }
    }

    pub(super) fn is_saving(&self) -> bool {
        if self.0.saving.try_get().unwrap_or(false) || self.0.basic.is_saving() {
            return true;
        }
        if self.0.tags.as_ref().is_some_and(TagEditor::is_saving) {
            return true;
        }
        #[cfg(unix)]
        if self
            .0
            .permissions
            .as_ref()
            .is_some_and(PermissionEditor::is_saving)
        {
            return true;
        }
        #[cfg(target_os = "linux")]
        if self
            .0
            .comment
            .as_ref()
            .is_some_and(CommentEditor::is_saving)
        {
            return true;
        }
        false
    }

    pub(super) fn is_saving_untracked(&self) -> bool {
        if self.0.saving.try_get_untracked().unwrap_or(false) || self.0.basic.is_saving_untracked()
        {
            return true;
        }
        if self
            .0
            .tags
            .as_ref()
            .is_some_and(TagEditor::is_saving_untracked)
        {
            return true;
        }
        #[cfg(unix)]
        if self
            .0
            .permissions
            .as_ref()
            .is_some_and(PermissionEditor::is_saving_untracked)
        {
            return true;
        }
        #[cfg(target_os = "linux")]
        if self
            .0
            .comment
            .as_ref()
            .is_some_and(CommentEditor::is_saving_untracked)
        {
            return true;
        }
        false
    }

    pub(super) fn can_save(&self) -> bool {
        if self.is_saving() {
            return false;
        }
        let active = self.0.active_tab.try_get().unwrap_or_default();
        let active_loading = match active.as_str() {
            "basic" => self.0.basic.is_loading(),
            "tags" => self.0.tags.as_ref().is_some_and(TagEditor::is_loading),
            #[cfg(unix)]
            "permissions" => self
                .0
                .permissions
                .as_ref()
                .is_some_and(PermissionEditor::is_loading),
            #[cfg(target_os = "linux")]
            "comment" => self
                .0
                .comment
                .as_ref()
                .is_some_and(CommentEditor::is_loading),
            _ => false,
        };
        if active_loading {
            return false;
        }

        self.0.basic.available()
            || self.0.tags.as_ref().is_some_and(TagEditor::available)
            || {
                #[cfg(unix)]
                {
                    self.0
                        .permissions
                        .as_ref()
                        .is_some_and(PermissionEditor::can_save)
                }
                #[cfg(not(unix))]
                {
                    false
                }
            }
            || {
                #[cfg(target_os = "linux")]
                {
                    self.0
                        .comment
                        .as_ref()
                        .is_some_and(CommentEditor::available)
                }
                #[cfg(not(target_os = "linux"))]
                {
                    false
                }
            }
    }

    fn focus_tab(&self, id: &str) {
        match id {
            "basic" => self.0.basic.focus(),
            "tags" => {
                if let Some(tags) = self.0.tags.as_ref() {
                    tags.focus();
                }
            }
            #[cfg(target_os = "linux")]
            "comment" => {
                if let Some(comment) = self.0.comment.as_ref() {
                    comment.focus();
                }
            }
            _ => {}
        }
    }

    pub(super) fn save(&self, close: impl FnOnce() + 'static) {
        if self.is_saving_untracked() {
            return;
        }
        if self.0.basic.validate_draft().is_err() {
            let _ = self.0.active_tab.try_set(EditTab::Basic.id().to_owned());
            self.0.basic.focus();
            return;
        }
        if let Some(tags) = self.0.tags.as_ref()
            && tags.available_untracked()
            && tags.validate_and_commit_draft().is_err()
        {
            let _ = self.0.active_tab.try_set(EditTab::Tags.id().to_owned());
            tags.focus();
            return;
        }

        let mut pending = VecDeque::new();
        if self.0.basic.has_changes_untracked() {
            pending.push_back(EditTab::Basic);
        }
        if self
            .0
            .tags
            .as_ref()
            .is_some_and(TagEditor::has_changes_untracked)
        {
            pending.push_back(EditTab::Tags);
        }
        #[cfg(target_os = "linux")]
        if self
            .0
            .comment
            .as_ref()
            .is_some_and(CommentEditor::has_changes_untracked)
        {
            pending.push_back(EditTab::Comment);
        }
        #[cfg(unix)]
        if self
            .0
            .permissions
            .as_ref()
            .is_some_and(PermissionEditor::has_changes_untracked)
        {
            pending.push_back(EditTab::Permissions);
        }

        if pending.is_empty() {
            close();
            return;
        }

        let batch = SaveBatch {
            pending,
            #[cfg(unix)]
            expected_identity: self.0.basic.identity_untracked(),
            first_problem: None,
            any_committed: false,
            tags_saved: false,
            close: Some(Box::new(close)),
        };
        *self.0.save_phase.borrow_mut() = SavePhase::Saving(batch);
        let _ = self.0.saving.try_set(true);
        self.dispatch_next_step();
    }

    fn dispatch_next_step(&self) {
        #[cfg(unix)]
        let next = {
            let mut phase = self.0.save_phase.borrow_mut();
            match &mut *phase {
                SavePhase::Idle => return,
                SavePhase::Saving(batch) => match batch.pending.pop_front() {
                    Some(step) => Ok((step, batch.expected_identity)),
                    None => {
                        let SavePhase::Saving(finished) =
                            std::mem::replace(&mut *phase, SavePhase::Idle)
                        else {
                            return;
                        };
                        Err(finished)
                    }
                },
            }
        };
        #[cfg(not(unix))]
        let next = {
            let mut phase = self.0.save_phase.borrow_mut();
            match &mut *phase {
                SavePhase::Idle => return,
                SavePhase::Saving(batch) => match batch.pending.pop_front() {
                    Some(step) => Ok(step),
                    None => {
                        let SavePhase::Saving(finished) =
                            std::mem::replace(&mut *phase, SavePhase::Idle)
                        else {
                            return;
                        };
                        Err(finished)
                    }
                },
            }
        };

        #[cfg(unix)]
        let (step, expected_identity) = match next {
            Ok(step) => step,
            Err(batch) => {
                self.finish_batch(batch);
                return;
            }
        };
        #[cfg(not(unix))]
        let step = match next {
            Ok(step) => step,
            Err(batch) => {
                self.finish_batch(batch);
                return;
            }
        };

        let next_editor = self.clone();
        match step {
            EditTab::Basic => {
                self.0.basic.save_result(move |outcome| {
                    next_editor.on_basic_done(outcome);
                });
            }
            EditTab::Tags => {
                if let Some(tags) = self.0.tags.as_ref() {
                    tags.save_result(
                        #[cfg(unix)]
                        expected_identity,
                        move |outcome| next_editor.on_step_done(EditTab::Tags, outcome),
                    );
                } else {
                    self.on_step_done(EditTab::Tags, StepOutcome::Unchanged);
                }
            }
            #[cfg(unix)]
            EditTab::Permissions => {
                if let Some(perms) = self.0.permissions.as_ref() {
                    perms.save_result(expected_identity, move |outcome| {
                        next_editor.on_step_done(EditTab::Permissions, outcome);
                    });
                } else {
                    self.on_step_done(EditTab::Permissions, StepOutcome::Unchanged);
                }
            }
            #[cfg(target_os = "linux")]
            EditTab::Comment => {
                if let Some(comment) = self.0.comment.as_ref() {
                    comment.save_result(
                        #[cfg(unix)]
                        expected_identity,
                        move |outcome| next_editor.on_step_done(EditTab::Comment, outcome),
                    );
                } else {
                    self.on_step_done(EditTab::Comment, StepOutcome::Unchanged);
                }
            }
        }
    }

    fn on_basic_done(&self, outcome: BasicSaveOutcome) {
        let renamed_path = outcome.renamed.as_ref().map(|r| r.path.clone());
        #[cfg(unix)]
        let renamed_identity = outcome.renamed.as_ref().and_then(|r| r.identity);
        let had_rename = renamed_path.is_some();

        // Always propagate a committed rename to `current_path` and sibling tabs before
        // running or halting subsequent steps so nothing can ever mutate `original_path`.
        if let Some(new_path) = renamed_path {
            self.propagate_renamed_path(new_path);
        }

        {
            let mut phase = self.0.save_phase.borrow_mut();
            let SavePhase::Saving(batch) = &mut *phase else {
                return;
            };
            if had_rename || outcome.favorite_updated {
                batch.any_committed = true;
            }
            #[cfg(unix)]
            if had_rename {
                batch.expected_identity = renamed_identity;
            }
            match outcome.ownership {
                OwnershipOutcome::Unchanged => {}
                #[cfg(unix)]
                OwnershipOutcome::Saved => {
                    batch.any_committed = true;
                }
                #[cfg(unix)]
                OwnershipOutcome::Failed { identity_lost } => {
                    batch.first_problem.get_or_insert(EditTab::Basic);
                    if identity_lost {
                        batch.expected_identity = None;
                        batch.pending.clear();
                    }
                }
            }
            if outcome.rename_failed {
                batch.first_problem.get_or_insert(EditTab::Basic);
                batch.pending.clear();
            }
            // If rename succeeded but target identity could not be verified, halt dependent writes.
            #[cfg(unix)]
            if had_rename && batch.expected_identity.is_none() {
                batch.pending.clear();
            }
        }

        self.dispatch_next_step();
    }

    fn on_step_done(&self, step: EditTab, outcome: StepOutcome) {
        {
            let mut phase = self.0.save_phase.borrow_mut();
            let SavePhase::Saving(batch) = &mut *phase else {
                return;
            };
            match outcome {
                StepOutcome::Saved => {
                    batch.any_committed = true;
                    if step == EditTab::Tags {
                        batch.tags_saved = true;
                    }
                }
                StepOutcome::Unchanged => {}
                #[cfg(unix)]
                StepOutcome::Cancelled { committed } => {
                    batch.any_committed |= committed;
                    batch.first_problem.get_or_insert(step);
                }
                StepOutcome::Failed { committed } => {
                    batch.any_committed |= committed;
                    batch.first_problem.get_or_insert(step);
                }
            }
        }
        self.dispatch_next_step();
    }

    fn finish_batch(&self, mut batch: SaveBatch) {
        let _ = self.0.saving.try_set(false);
        let current_path = self
            .0
            .current_path
            .try_get_untracked()
            .unwrap_or_else(|| self.0.original_path.clone());
        let renamed = current_path != self.0.original_path;
        if (batch.any_committed || renamed)
            && let Some(ctx) = self.0.ctx.upgrade()
        {
            if renamed {
                Navigator(&ctx).reveal_paths(vec![current_path.clone()]);
                Lifecycle(&ctx).refresh_affected(&[self.0.original_path.clone(), current_path]);
            } else {
                Lifecycle(&ctx).refresh_affected(std::slice::from_ref(&self.0.original_path));
            }
            ctx.bump_details_revision();
            if batch.tags_saved {
                Navigator(&ctx).refresh_tag_tabs();
            }
            if batch.first_problem.is_none() {
                ctx.report_success(i18n::text_untracked("details-properties-saved"));
            }
        }
        if let Some(problem_tab) = batch.first_problem {
            let id = problem_tab.id();
            let _ = self.0.active_tab.try_set(id.to_owned());
            self.focus_tab(id);
        } else if let Some(callback) = batch.close.take() {
            callback();
        }
    }

    pub(super) fn fields(&self, on_enter_submit: impl Fn() + 'static) -> AnyView {
        install_editor_stylesheet();
        let submit = Rc::new(on_enter_submit);

        if self.0.tabs.len() == 1 {
            let single = match self.0.tabs[0] {
                EditTab::Basic => {
                    let s = Rc::clone(&submit);
                    self.0.basic.fields(move || s())
                }
                EditTab::Tags => self
                    .0
                    .tags
                    .as_ref()
                    .map_or_else(|| AnyView::new(()), TagEditor::fields),
                #[cfg(unix)]
                EditTab::Permissions => self
                    .0
                    .permissions
                    .as_ref()
                    .map_or_else(|| AnyView::new(()), PermissionEditor::fields),
                #[cfg(target_os = "linux")]
                EditTab::Comment => self.0.comment.as_ref().map_or_else(
                    || AnyView::new(()),
                    |c| {
                        let s = Rc::clone(&submit);
                        c.fields(move || s())
                    },
                ),
            };
            return AnyView::new(view! {
                column(class = "gds-files-item-editor__stage") {
                    {single}
                }
            });
        }

        let active_tab = self.0.active_tab;
        let active_value = Signal::derive_local(move || active_tab.try_get().unwrap_or_default());
        let focus_editor = self.clone();
        let tab_binding = Binding::controlled(active_value, move |next: String| {
            let _ = active_tab.try_set(next.clone());
            focus_editor.focus_tab(&next);
        });

        let triggers: Vec<AnyView> = self
            .0
            .tabs
            .iter()
            .copied()
            .map(|tab| {
                let id = tab.id();
                let label_key = tab.label_key();
                let icon = tab.icon();
                AnyView::new(view! {
                    TabsTrigger(
                        value = id,
                        class = "gds-files-item-editor__tabs-trigger",
                        a11y:label = move || SharedString::from(i18n::text(label_key)),
                    ) {
                        Icon(
                            name = icon,
                            size = 14.0,
                            class = "gds-files-item-editor__tab-icon",
                            a11y:hidden = true,
                        )
                        text {{move || i18n::text(label_key)}}
                    }
                })
            })
            .collect();

        let basic_panel = {
            let basic = self.0.basic.clone();
            let s = Rc::clone(&submit);
            AnyView::new(view! {
                TabsContent(
                    value = EditTab::Basic.id(),
                    keep_mounted = true,
                    class = "gds-files-item-editor__panel",
                ) {
                    {basic.fields({
                        let s = Rc::clone(&s);
                        move || s()
                    })}
                }
            })
        };

        let tags_panel = self.0.tags.as_ref().map(|tags| {
            let tags = tags.clone();
            AnyView::new(view! {
                TabsContent(
                    value = EditTab::Tags.id(),
                    keep_mounted = true,
                    class = "gds-files-item-editor__panel",
                ) {
                    {tags.fields()}
                }
            })
        });

        #[cfg(unix)]
        let permissions_panel = self.0.permissions.as_ref().map(|perms| {
            let perms = perms.clone();
            AnyView::new(view! {
                TabsContent(
                    value = EditTab::Permissions.id(),
                    keep_mounted = true,
                    class = "gds-files-item-editor__panel",
                ) {
                    {perms.fields()}
                }
            })
        });
        #[cfg(not(unix))]
        let permissions_panel: Option<AnyView> = None;

        #[cfg(target_os = "linux")]
        let comment_panel = self.0.comment.as_ref().map(|comment| {
            let comment = comment.clone();
            let s = Rc::clone(&submit);
            AnyView::new(view! {
                TabsContent(
                    value = EditTab::Comment.id(),
                    keep_mounted = true,
                    class = "gds-files-item-editor__panel",
                ) {
                    {comment.fields({
                        let s = Rc::clone(&s);
                        move || s()
                    })}
                }
            })
        });
        #[cfg(not(target_os = "linux"))]
        let comment_panel: Option<AnyView> = None;

        AnyView::new(view! {
            Tabs(
                value = tab_binding,
                activation = TabsActivation::Manual,
                class = "gds-files-item-editor__tabs",
            ) {
                box(class = "gds-files-item-editor__tabs-header") {
                    TabsList(
                        variant = TabsListVariant::Line,
                        class = "gds-files-item-editor__tabs-list",
                    ) {
                        {triggers}
                    }
                }
                column(class = "gds-files-item-editor__stage") {
                    {basic_panel}
                    {tags_panel}
                    {permissions_panel}
                    {comment_panel}
                }
            }
        })
    }
}

#[cfg(test)]
mod tests;
